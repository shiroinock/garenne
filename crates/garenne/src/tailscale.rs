//! この Mac の tailscaled に聞く(LocalAPI。`tailscale` コマンドが使うのと同じソケット)。スマホの口が、待ち受ける
//! アドレスと、つないできた相手が誰かを知るのに使う。

use anyhow::{Context, Result, bail};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::UnixStream;

/// 試験で、tailscaled の振りを指す。指したときは、相手が root かと、tailnet のアドレスかを見ない
const FAKE_ENV: &str = "GARENNE_FAKE_TAILSCALED";
const SOCKETS: [&str; 2] = ["/var/run/tailscaled.socket", "/run/tailscale/tailscaled.sock"];
const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_ANSWER: usize = 1 << 20;

/// tailnet の端末
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// 端末の変わらない ID
    pub id: String,
    pub name: String,
    user: i64,
    /// tailnet の名前(端末の正式な名前の、最初の区切りの後ろ)
    tailnet: String,
    /// 人でなくタグのもの、ほかの tailnet から共有されたもの
    foreign: bool,
}

/// この Mac と、そのアドレス
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Me {
    pub node: Node,
    pub ip: IpAddr,
}

fn fake() -> Option<PathBuf> {
    std::env::var_os(FAKE_ENV).map(PathBuf::from)
}

async fn get(path: &str) -> Result<Value> {
    let ask = async {
        let fake = fake();
        let sock = match &fake {
            Some(p) => p.clone(),
            None => SOCKETS.iter().map(PathBuf::from).find(|p| p.exists()).context(
                "tailscaled のソケットが無い(動いていないか、アプリ版の Tailscale。使えるのは、コマンドラインで入れる tailscaled だけ)",
            )?,
        };
        let stream = UnixStream::connect(&sock).await.context("tailscaled につなげない")?;
        // ほかのユーザーが、同じ場所で tailscaled のふりをしていないか
        if fake.is_none() && stream.peer_cred()?.uid() != 0 {
            bail!("tailscaled のソケットの相手が root でない: {}", sock.display());
        }
        let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        tokio::spawn(conn);
        let req = hyper::Request::get(path).header("host", "local-tailscaled.sock").body(Empty::<Bytes>::new())?;
        let res = send.send_request(req).await?;
        let status = res.status();
        if !status.is_success() {
            bail!("tailscaled が断った({status})");
        }
        let body = Limited::new(res.into_body(), MAX_ANSWER).collect().await;
        let body = body.map_err(|e| anyhow::anyhow!("tailscaled の答えを読めない: {e}"))?.to_bytes();
        serde_json::from_slice(&body).context("tailscaled の答えが JSON でない")
    };
    tokio::time::timeout(TIMEOUT, ask).await.context("tailscaled が答えない")?
}

fn node(who: &Value) -> Result<Node> {
    let n = &who["Node"];
    let user = n["User"].as_i64().context("tailscaled の答えに、端末のユーザーが無い")?;
    let id = n["StableID"].as_str().filter(|s| !s.is_empty()).context("tailscaled の答えに、端末の ID が無い")?;
    // StableTailnetID は、この Mac 自身にしか付かないので、比べるのには使えない
    let full = n["Name"].as_str().unwrap_or_default().trim_end_matches('.');
    let tailnet = full.split_once('.').map(|(_, t)| t).filter(|t| !t.is_empty());
    let tailnet = tailnet.context("tailscaled の答えに、tailnet の名前が無い")?;
    let some = |k: &str| match &n[k] {
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Number(x) => x.as_i64() != Some(0),
        _ => true,
    };
    Ok(Node {
        id: id.into(),
        name: n["ComputedName"].as_str().unwrap_or("名前の分からない端末").into(),
        user,
        tailnet: tailnet.into(),
        foreign: user == 0 || some("Tags") || some("Sharer") || who["UserProfile"]["ID"].as_i64() != Some(user),
    })
}

/// そのアドレスの端末。tailnet のものでなければ失敗する
pub async fn whois(addr: SocketAddr) -> Result<Node> {
    node(&get(&format!("/localapi/v0/whois?proto=tcp&addr={addr}")).await?)
}

/// tailnet のアドレスか(100.64.0.0/10 と fd7a:115c:a1e0::/48)
fn in_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.octets()[0] == 100 && v.octets()[1] & 0xc0 == 64,
        IpAddr::V6(v) => v.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

pub async fn me() -> Result<Me> {
    let s = get("/localapi/v0/status?peers=false").await?;
    if s["BackendState"] != "Running" {
        bail!("Tailscale がつながっていない(ログインしているかを確かめる)");
    }
    let ips = s["Self"]["TailscaleIPs"].as_array().into_iter().flatten();
    let mut ips: Vec<IpAddr> = ips.filter_map(|i| i.as_str()?.parse().ok()).collect();
    ips.sort_by_key(|i| i.is_ipv6());
    let ip = ips.into_iter().find(|i| fake().is_some() || in_tailnet(*i));
    let ip = ip.context("この Mac の tailnet のアドレスが分からない")?;
    let node = whois(SocketAddr::new(ip, 1)).await?;
    if s["Self"]["ID"] != node.id.as_str() {
        bail!("tailscaled の答えが食い違う(この Mac の ID が合わない)");
    }
    if node.foreign {
        bail!("この Mac が、人のユーザーでなくタグの端末になっているので、相手が自分かを確かめられない");
    }
    Ok(Me { node, ip })
}

impl Me {
    /// 相手を通してよいか。だめなら、そのわけ
    pub fn admits(&self, who: &Node) -> Result<(), &'static str> {
        if who.id == self.node.id {
            return Err("この Mac からは開けない(スマホから開く)");
        }
        if who.foreign || who.user != self.node.user || who.tailnet != self.node.tailnet {
            return Err("自分の端末でない");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn who(edit: impl Fn(&mut Value)) -> Result<Node> {
        let mut v = json!({"Node": {"StableID": "phone", "ComputedName": "iphone", "User": 7, "Name": "iphone.my.ts.net."},
            "UserProfile": {"ID": 7}});
        edit(&mut v);
        node(&v)
    }

    #[test]
    fn only_my_other_devices_are_admitted() {
        let me = Me {
            node: who(|v| {
                (v["Node"]["StableID"], v["Node"]["Name"]) = ("mac".into(), "mac.my.ts.net.".into());
                // 本物は、自分自身にだけ付ける
                v["Node"]["StableTailnetID"] = "t".into();
            })
            .unwrap(),
            ip: [100, 64, 0, 1].into(),
        };
        assert_eq!(me.admits(&who(|_| ()).unwrap()), Ok(()));
        assert!(me.admits(&me.node).unwrap_err().contains("この Mac"));
        let other: [fn(&mut Value); 5] = [
            |v| (v["Node"]["User"], v["UserProfile"]["ID"]) = (8.into(), 8.into()),
            |v| v["UserProfile"]["ID"] = 8.into(),
            |v| v["Node"]["Tags"] = json!(["tag:server"]),
            |v| v["Node"]["Sharer"] = 9.into(),
            |v| v["Node"]["Name"] = "iphone.other.ts.net.".into(),
        ];
        for (i, edit) in other.into_iter().enumerate() {
            assert!(me.admits(&who(edit).unwrap()).is_err(), "{i}");
        }
        assert!(who(|v| v["Node"]["User"] = Value::Null).is_err());
        assert!(who(|v| v["Node"]["StableID"] = "".into()).is_err());
        assert!(who(|v| v["Node"]["Name"] = "iphone".into()).is_err());
    }

    #[test]
    fn only_tailnet_addresses_are_used() {
        for (ip, want) in [
            ("100.64.0.1", true),
            ("100.127.255.1", true),
            ("100.128.0.1", false),
            ("100.1.0.1", false),
            ("0.0.0.0", false),
            ("192.168.1.2", false),
            ("127.0.0.1", false),
            ("fd7a:115c:a1e0::1", true),
            ("::", false),
            ("fd00::1", false),
        ] {
            assert_eq!(in_tailnet(ip.parse().unwrap()), want, "{ip}");
        }
    }
}
