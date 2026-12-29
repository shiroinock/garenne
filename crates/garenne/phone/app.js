// スマホの画面。本体(crates/garenne/src/server/phone.rs)から一覧を取り、質問に答える。
// 文はどれも textContent で置き、HTML としては読ませない(質問の文には、外から来たものが入りうるので)。
'use strict'

const EVERY_MS = 3000
const OTHER = 'other'
const UNSURE = 'つながりが切れて、答えが届いたか分からない'
const TOKEN = 'token'
const $ = (id) => document.getElementById(id)

function el(tag, props = {}, ...kids) {
  const e = Object.assign(document.createElement(tag), props)
  e.append(...kids.filter((k) => k != null))
  return e
}

/** 本体に頼む。断られたら、本体の理由で失敗する */
async function ask(path, body, seconds = 10) {
  const token = localStorage.getItem(TOKEN) ?? ''
  // Cookie にはしない(同じ Mac のほかのポートのサービスにも送られるので)
  const headers = { 'x-garenne': '1', authorization: `Bearer ${token}` }
  if (body) headers['content-type'] = 'application/json'
  const r = await fetch(path, { method: body ? 'POST' : 'GET', headers, body: body && JSON.stringify(body), cache: 'no-store',
    // Mac が眠ると、答えも断りも来ない。待ち続けて、古い一覧を今のもののように見せない
    signal: AbortSignal.timeout(seconds * 1000) })
  if (r.ok) return r
  const said = (await r.text()).slice(0, 500)
  let why = said
  try { why = JSON.parse(said).error } catch {}
  throw Object.assign(new Error(why || `本体に断られた(${r.status})`), { status: r.status, token })
}

// ---- 登録

function showPair() {
  // 登録が済んだら、変わっていなくても一覧を出し直す
  stamp = boardStamp = ''
  $('home').hidden = $('board').hidden = $('tabs').hidden = true
  $('pair').hidden = false
  $('pair-hint').hidden = isHome()
}

const isHome = () => navigator.standalone === true || matchMedia('(display-mode: standalone)').matches

async function pair(code) {
  const button = $('pair-form').querySelector('button')
  button.disabled = true
  $('pair-error').hidden = true
  try {
    const got = await (await ask('/api/pair', { code, home: isHome() }, 20)).json()
    localStorage.setItem(TOKEN, got.token)
    $('code').value = ''
    $('pair').hidden = true
    await refresh()
  } catch (e) {
    $('pair-error').textContent = e.status ? e.message : 'Mac につながらない。Tailscale がつながっているかを確かめる'
    $('pair-error').hidden = false
  }
  button.disabled = false
}

$('pair-form').addEventListener('submit', (e) => {
  e.preventDefault()
  pair($('code').value)
})

// ---- 書きかけ(読み込み直しても残るように、このタブの中に置く)

const drafts = (() => { try { return JSON.parse(sessionStorage.getItem('drafts')) || {} } catch { return {} } })()
const draft = (id) => (drafts[id] ??= { choice: null, text: '', note: '' })
const keep = () => { try { sessionStorage.setItem('drafts', JSON.stringify(drafts)) } catch {} }

// ---- 背景の文(見出し・箇条書き・表・コード・リンク・画像だけを読む)

function inline(text, images) {
  const out = []
  const names = images.map((i) => i.text).sort((a, b) => b.length - a.length)
  const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const parts = [
    '!?\\[([^\\]\\n]*)\\]\\(([^)\\s]+)\\)', '`+([^`\\n]+)`+', '\\*\\*([^*\\n]+)\\*\\*',
    // 後ろに続く日本語や、文の終わりの点は入れない
    "(https?://[A-Za-z0-9\\-._~:/?#@!$&'*+,;=%]*[A-Za-z0-9\\-_~/#=&%])", ...(names.length ? [`(${names.map(esc).join('|')})`] : []),
  ]
  const re = new RegExp(parts.join('|'), 'g')
  const nameOf = (p) => images.find((i) => i.text === p)?.name
  const link = (href, label) => /^https?:\/\//.test(href)
    ? el('a', { href, textContent: label, target: '_blank', rel: 'noopener noreferrer' }) : el('span', { textContent: label })
  let at = 0
  for (const m of text.matchAll(re)) {
    out.push(text.slice(at, m.index))
    at = m.index + m[0].length
    if (m[2] !== undefined) out.push(link(m[2], m[1] || nameOf(m[2]) || m[2]))
    else if (m[3] !== undefined) out.push(el('code', { textContent: nameOf(m[3]) ?? m[3] }))
    else if (m[4] !== undefined) out.push(el('strong', { textContent: m[4] }))
    else if (m[5] !== undefined) out.push(link(m[5], m[5]))
    else out.push(nameOf(m[0]) ?? m[0])
  }
  out.push(text.slice(at))
  return out
}

function background(text, images) {
  const box = el('div', { className: 'back' })
  const lines = text.split(/\r?\n/)
  const seen = new Set()
  let row = []
  const shots = () => {
    if (row.length) box.append(el('div', { className: row.length === 1 ? 'shots one' : 'shots' }, ...row.map(shot)))
    row = []
  }
  // 画像は、書いてある段落のすぐ後ろに並べる
  const put = (raw, ...els) => {
    const here = images.filter((i) => raw.includes(i.text) && !seen.has(i.key))
    if (!here.length) shots()
    box.append(...els)
    here.forEach((i) => seen.add(i.key))
    row.push(...here)
  }
  const item = /^\s*(?:[-*・]|(\d+)[.)])\s+(.*)$/
  // ``` の後ろにまた ` があれば、1行で閉じたコードで、囲みの始まりではない
  const fence = (l) => /^\s*```[^`]*$/.test(l)
  const special = (l) => fence(l) || /^#{1,6}\s/.test(l) || item.test(l) || /^\s*\|/.test(l) || !l.trim()
  let i = 0
  while (i < lines.length) {
    const l = lines[i]
    if (!l.trim()) { i++; continue }
    const from = i
    if (fence(l)) {
      i++
      while (i < lines.length && !/^\s*```/.test(lines[i])) i++
      put('', el('pre', {}, el('code', { textContent: lines.slice(from + 1, i).join('\n') })))
      i++
    } else if (/^#{1,6}\s/.test(l)) {
      put(l, el('h4', {}, ...inline(l.replace(/^#+\s+/, ''), images)))
      i++
    } else if (item.test(l)) {
      // 開いている並びを、浅いものから。字下げが深くなれば中に作り、番号と点が替われば別の並びにする
      const tops = []
      let open = []
      while (i < lines.length && (item.test(lines[i]) || (/^\s+\S/.test(lines[i]) && !fence(lines[i])))) {
        const m = item.exec(lines[i])
        if (m) {
          const depth = /^\s*/.exec(lines[i])[0].length
          const tag = m[1] ? 'OL' : 'UL'
          open = open.filter((o) => o.depth < depth || (o.depth === depth && o.list.tagName === tag))
          if (open.at(-1)?.depth !== depth) {
            const list = el(tag)
            if (open.length) open.at(-1).list.lastChild.append(list)
            else tops.push(list)
            open.push({ depth, list })
          }
          // 番号は、書いてあるとおりに出す(番号で答えることがあるので)
          open.at(-1).list.append(el('li', m[1] ? { value: Number(m[1]) } : {}, ...inline(m[2], images)))
        } else open.at(-1).list.lastChild.append(el('br'), ...inline(lines[i].trim(), images))
        i++
      }
      put(lines.slice(from, i).join('\n'), ...tops)
    } else if (/^\s*\|/.test(l)) {
      while (i < lines.length && /^\s*\|/.test(lines[i])) i++
      // 見出しのすぐ下の区切りだけを除く(中身が「-」だけの行は残す)
      const rows = lines.slice(from, i).filter((r, n) => n !== 1 || !/^\s*\|?(\s*:?-+:?\s*\|)*\s*(:?-+:?)?\s*$/.test(r))
      const cells = (r) => r.trim().replace(/^\||\|$/g, '').split('|')
      const table = el('table', {}, ...rows.map((r, n) => el('tr', {}, ...cells(r).map((c) => el(n ? 'td' : 'th', {}, ...inline(c.trim(), images))))))
      put(lines.slice(from, i).join('\n'), el('div', { className: 'wide', tabIndex: 0 }, table))
    } else {
      const p = el('p')
      do {
        if (i > from) p.append(el('br'))
        p.append(...inline(lines[i++], images))
      } while (i < lines.length && !special(lines[i]))
      put(lines.slice(from, i).join('\n'), p)
    }
  }
  // コードの中などに書かれていて、まだ出していないもの
  row.push(...images.filter((i) => !seen.has(i.key)))
  shots()
  return box
}

function shot(image) {
  const img = el('img', { alt: image.name })
  const name = el('span', { textContent: image.name })
  const button = el('button', { type: 'button', className: 'shot' }, img, name)
  const load = async () => {
    unread.delete(load)
    name.textContent = image.name
    try {
      const b = await inTurn(async () => (dropped.has(img) ? null : (await ask(`/api/image/${image.key}`, null, 60)).blob()))
      if (b && !dropped.has(img)) img.src = URL.createObjectURL(b)
    } catch (e) {
      name.textContent = `${image.name}(開けない。押すと、もう一度読む)`
      // つながらなかっただけなら、つながったときに読み直す
      // (時間切れは、繰り返しても同じことが多いので、押したときだけ)
      if (!e.status && e.name !== 'TimeoutError' && !dropped.has(img)) unread.add(load)
    }
  }
  load()
  button.addEventListener('click', () => {
    if (!img.src) return load()
    $('viewer-image').src = img.src
    $('viewer-image').alt = image.name
    $('viewer').className = ''
    $('viewer').showModal()
  })
  return button
}

/** 画像は2枚ずつ読む(ブラウザが同時に開けるつなぎを使い切って、一覧と答えを待たせないように) */
let reading = 0
const queue = []
async function inTurn(f) {
  if (reading >= 2) await new Promise((go) => queue.push(go))
  else reading++
  try { return await f() } finally {
    // 次に譲る(譲る相手がいれば、数はそのまま)
    if (queue.length) queue.shift()()
    else reading--
  }
}

/** つながらずに読めなかった画像の、読み直し方 */
const unread = new Set()
const dropped = new WeakSet()
/** 使い終わった画像を、メモリから外す(あとから届くものも、置かないようにする) */
const drop = (card) => card.querySelectorAll('img').forEach((i) => {
  dropped.add(i)
  if (i.src) URL.revokeObjectURL(i.src)
})

$('viewer-close').addEventListener('click', () => $('viewer').close())
$('viewer-image').addEventListener('click', () => $('viewer').classList.toggle('big'))

// ---- 質問

function card(a, before) {
  const d = draft(a.id)
  // 読み直されたあとに質問が消えていても、何についての文かを言えるように
  Object.assign(d, { source: a.source, question: a.question })
  const box = el('article', { className: 'ask' })
  const text = el('textarea', { rows: 1, value: d.text })
  const textName = el('span')
  const textField = el('label', { className: 'field' }, textName, text)
  const note = el('textarea', { rows: 1, value: d.note })
  const noteName = el('span')
  const send = el('button', { type: 'button', className: 'send' })
  const error = el('p', { className: 'error', role: 'alert', hidden: !before?.error, textContent: before?.error ?? '' })
  const inputs = a.choices.map((c) => el('input', { type: 'radio', name: `c-${a.id}`, checked: c.key === d.choice, value: c.key }))
  /** 送っている途中か・通らなかったわけ・届いたか分からないか */
  const now = { sending: false, error: before?.error ?? '', lost: before?.lost ?? false }

  const picked = () => a.choices.find((c) => c.key === d.choice)
  const said = (c) => (c.key === OTHER ? d.note : d.text).trim()
  const sync = () => {
    const c = picked()
    textField.hidden = !c?.text || c.key === OTHER
    textName.textContent = c?.text ?? ''
    noteName.textContent = c?.key === OTHER ? '答え' : a.agent ? 'ひとこと(任意)' : 'リードへのひとこと(任意)'
    send.disabled = now.sending || !c || (!!c.text && !said(c))
    send.textContent = now.sending ? '送っている…' : '答える'
    inputs.forEach((i) => { i.checked = i.value === d.choice; i.disabled = now.sending })
    text.readOnly = note.readOnly = now.sending
    keep()
  }
  // 1行のものなので、改行は空白にする(本体は制御文字を断る)
  const write = (area, key) => area.addEventListener('input', () => {
    if (/[\n\r\t]/.test(area.value)) area.value = area.value.replace(/[\n\r\t]+/g, ' ')
    d[key] = area.value
    // 何も選ばずに書き始めたら、文だけで答えることにする
    if (key === 'note' && !d.choice && d.note && a.choices.some((c) => c.key === OTHER)) d.choice = OTHER
    sync()
  })
  write(text, 'text')
  write(note, 'note')
  inputs.forEach((i) => i.addEventListener('change', () => { d.choice = i.value; sync() }))
  send.addEventListener('click', async () => {
    const c = picked()
    if (!c || now.sending) return
    now.sending = true
    now.error = ''
    // 返事が来る前にページが読み直されても、送ったことが分かるように(すぐ下の sync で残す)
    const again = d.sent
    d.sent = true
    error.hidden = true
    sync()
    try {
      const line = d.note.trim()
      await ask('/api/answer', { ask: a.id, choice: c.key, text: c.text ? said(c) : null, note: c.key === OTHER || !line ? null : line }, 120)
      delete drafts[a.id]
      keep()
      now.sending = false
      box.classList.add('sent')
      drop(box)
      box.replaceChildren(el('p', { className: 'source', textContent: a.source }), el('p', { textContent: `答えた:${c.label}` }))
      answered.set(a.id, box)
      setTimeout(refresh, 300)
    } catch (e) {
      now.sending = false
      // 通らなかったと言い切れるのは、まだ聞いていると本体が確かめたとき(409)か、初めて送って断られたとき。前に送ったものの
      // 返事が届いていなければ、ほかの断り(410 は、もう聞いていない)では、前のものが届いたのかは分からないまま
      now.lost = !(e.status === 409 || (!again && e.status && e.status !== 500))
      if (!now.lost) delete d.sent
      now.error = !now.lost ? e.message
        : e.status === 410 ? `${UNSURE}。もう聞いていないので、前に送った答えが届いたか、ほかで答えたか、取り下げられたかのどれか`
          : `${UNSURE}${e.status ? `(${e.message})` : ''}。一覧が新しくなってもまだ残っていれば、もう一度答える`
      error.textContent = now.error
      error.hidden = false
      sync()
      // もう聞いていないものなら、断られたわけを残して片付ける
      stamp = ''
      refresh()
    }
  })
  box.append(...[
    a.source && el('p', { className: 'source', textContent: a.source }),
    d.moved && el('p', { className: 'error', textContent: `聞くことが変わった。書いていた文は移したので、選び直す${d.moved === 'sent' ? '(前の答えと一緒に、もう届いているかもしれない)' : ''}` }),
    el('h3', { textContent: a.question }),
    a.background && background(a.background, a.images),
    el('fieldset', {}, ...a.choices.map((c, n) => el('label', { className: 'pick' }, inputs[n], el('span', { textContent: c.label })))),
    textField, el('label', { className: 'field' }, noteName, note), send, error,
  ].filter(Boolean))
  box.querySelector('fieldset').setAttribute('aria-label', '答え')
  sync()
  return { box, now, ask: a }
}

/** 出ている質問(ID ごとの、中身と札)。変わっていない札は作り直さない(書いている途中でキーボードを閉じないように) */
const cards = new Map()
/** 答えたばかりの質問(一覧から消えるまで、もう押せないものを出しておく) */
const answered = new Map()
/** もう聞いていないのに、書いた文か、断られたわけが残っているもの(人が閉じるまで出しておく) */
const leftover = new Map()

/** 一覧から消えた質問を片付ける。書いた文と、断られたわけを、黙って捨てない */
function retire({ ask: a, now }, asks) {
  const d = drafts[a.id]
  const wrote = [d?.text, d?.note].map((s) => s?.trim()).filter(Boolean).join(' / ')
  // 送ったあとでページが読み直されていれば、now は空でも d.sent が残っている
  const unsure = now.lost || (d?.sent && !now.error)
  if (!wrote && !now.error && !unsure) return
  // `<仕事>/<種類>-<回>` の回だけが変わったなら、聞き直されたもの。閉じた PR(pr)の番号は、回ではない
  const kind = a.id.slice(0, a.id.lastIndexOf('-') + 1)
  const next = a.id.includes('/') && !kind.endsWith('/pr-') && asks.find((n) => n.id.startsWith(kind) && !drafts[n.id])
  if (next && wrote) drafts[next.id] = { choice: null, text: d.text, note: d.note, moved: unsure ? 'sent' : 'draft', source: next.source, question: next.question }
  if (next && !now.error && !unsure) return
  const box = el('article', { className: 'ask' },
    el('p', { className: 'source', textContent: a.source }), el('h3', { textContent: a.question }),
    el('p', { className: 'error', textContent: unsure ? `${UNSURE}。もう聞いていないので、この答えが届いたか、ほかで答えたか、取り下げられたかのどれか`
      : now.error ? `答えは通らなかった:${now.error}` : 'もう聞いていないので、答えは送っていない' }),
    wrote && !next ? el('p', { textContent: `書いていた文:${wrote}` }) : null)
  const close = el('button', { type: 'button', className: 'send', textContent: '閉じる' })
  close.addEventListener('click', () => { leftover.delete(a.id); box.remove() })
  box.append(close)
  leftover.set(a.id, box)
}

function place(parent, asks, title, first = []) {
  const want = [...first, ...asks.map((a) => {
    const json = JSON.stringify(a)
    const old = cards.get(a.id)
    if (answered.has(a.id)) return answered.get(a.id)
    // 送っている途中のものは、中身が変わっても、答えが返るまで替えない
    if (old?.json === json || old?.now.sending) return old.box
    if (old) drop(old.box)
    const made = card(a, old?.now)
    cards.set(a.id, { json, ...made })
    return made.box
  })]
  if (title && want.length) want.unshift(parent.querySelector('h2') ?? el('h2', { textContent: title }))
  for (const c of [...parent.children]) if (!want.includes(c)) c.remove()
  want.forEach((w, i) => { if (parent.children[i] !== w) parent.insertBefore(w, parent.children[i] ?? null) })
}

// ---- リードの様子

const AGENT = {
  working: '動いている', idle: '手が空いている', done: 'ひと区切りついた', blocked: 'Mac での操作を待っている',
  error: 'エラーで止まった', stopped: 'リードが動いていない', unknown: '様子が分からない',
}
const FLOW = {
  ready: 'これから始める', agent: 'リードが作業している', command: '検査やレビューを流している',
  judging: 'レビューの指摘を判定している', asking: '答えを待っている',
}

function lead(l) {
  const held = ['blocked', 'error', 'stopped'].includes(l.agent.state)
  const steps = el('div', { className: 'steps', ariaHidden: 'true' }, ...l.steps.map((s) => el('i', { className: s })))
  const now = l.waiting ? `${l.waiting}を待っている` : FLOW[l.flow]
  const p = l.prs
  return el('article', { className: 'lead' },
    el('h3', { textContent: l.title }),
    l.steps.length ? steps : null,
    l.step ? el('p', { textContent: `${l.step}:${now}`, className: l.flow === 'asking' ? 'hold' : '' }) : null,
    el('p', { textContent: (AGENT[l.agent.state] ?? l.agent.state) + (held && l.agent.msg ? `:${l.agent.msg}` : ''), className: held ? 'hold' : '' }),
    p ? el('p', { textContent: `PR ${p.merged} / ${p.total} 本マージ済み${p.open.length ? `。開いている:${p.open.join('、')}` : ''}` }) : null)
}

// ---- 一覧

function show(s) {
  const mine = s.asks.filter((a) => a.mine)
  const ids = new Set(s.asks.map((a) => a.id))
  // 送っている途中のものは、答えが返るまで残す
  const waiting = []
  for (const [id, c] of cards) {
    if (ids.has(id)) continue
    if (c.now.sending) { waiting.push(c.box); continue }
    if (!answered.has(id)) retire(c, s.asks)
    delete drafts[id]
    drop(c.box)
    cards.delete(id)
  }
  for (const id of answered.keys()) if (!ids.has(id)) answered.delete(id)
  for (const id of Object.keys(drafts)) {
    if (ids.has(id) || cards.has(id)) continue
    // 札が無いのは、ページが読み直されたあとに消えたもの
    const { source, question } = drafts[id]
    if (question && !leftover.has(id) && !answered.has(id)) retire({ ask: { id, source, question }, now: {} }, s.asks)
    delete drafts[id]
  }
  keep()
  const left = mine.filter((a) => !answered.has(a.id)).length
  $('count').textContent = left ? `${left} 件が答えを待っている` : '答えを待っているものは無い'
  document.title = left ? `(${left}) garenne` : 'garenne'
  place($('mine'), mine, '', [...leftover.values(), ...waiting])
  place($('others'), s.asks.filter((a) => !a.mine), 'リードが対応中の質問(ここから答えてもよい)')
  const desk = s.desk ? `窓口:${AGENT[s.desk.state] ?? s.desk.state}` : '窓口はいない'
  $('leads').replaceChildren(
    el('h2', { textContent: `リードの様子(${s.leads.length} 人)` }), el('p', { className: 'quiet', textContent: desk }), ...s.leads.map(lead))
  badge('n-asks', left)
  badge('n-candidates', s.candidates ?? 0)
  turn()
}

// ---- 看板

const LANES = [
  ['candidate', '候補(選ぶまで始まらない)'], ['todo', '着手してよい'], ['assigned', '作業中'], ['done', '済み'], ['cancelled', '取りやめ'],
]
/** 広げている札と列(取り直しても閉じないように) */
const unfolded = new Set(['lane-candidate', 'lane-todo', 'lane-assigned'])
/** 着手の印を送っているもの・断られたわけ */
const picking = new Map()
/** 選ぼうとしたものの題(看板から消えたあとも言えるように) */
const titles = new Map()

function fold(key, props, ...kids) {
  const d = el('details', { ...props, open: unfolded.has(key) }, ...kids)
  d.addEventListener('toggle', () => (d.open ? unfolded.add(key) : unfolded.delete(key)))
  return d
}

function ticket(t) {
  const meta = [t.priority === 'high' ? el('span', { className: 'high', textContent: '優先度 高' }) : t.priority === 'low' ? '優先度 低' : null, t.repo, t.by && `書いた:${t.by}`]
    .filter(Boolean).flatMap((x, i) => (i ? [' · ', x] : [x]))
  const head = el('summary', {}, t.title, meta.length ? el('p', { className: 'meta' }, ...meta) : null,
    t.step ? el('p', { className: 'meta', textContent: `いま:${t.step}` }) : null,
    t.waiting.length ? el('p', { className: 'meta', textContent: `先に済ませるもの:${t.waiting.join('、')}` }) : null,
    t.steps.length ? el('div', { className: 'steps', ariaHidden: 'true' }, ...t.steps.map((s) => el('i', { className: s }))) : null)
  const kids = [t.body ? background(t.body, []) : el('p', { className: 'quiet', textContent: '説明は無い' })]
  // 押し間違えないように、広げたところにだけ置く
  if (t.state === 'candidate') {
    const p = picking.get(t.id)
    const button = el('button', { type: 'button', className: 'pickable', disabled: p === true, textContent: p === true ? '送っている…' : '着手してよい' })
    button.addEventListener('click', () => pick(t.id))
    if (typeof p === 'string') kids.push(el('p', { className: 'error', role: 'alert', textContent: p }))
    kids.push(button)
  }
  return fold(t.id, { className: 'ticket' }, head, ...kids)
}

let boardState = null

async function pick(id) {
  if (picking.get(id) === true) return
  picking.set(id, true)
  titles.set(id, boardState.tickets.find((t) => t.id === id)?.title)
  drawBoard()
  try {
    await ask('/api/pick', { ticket: id }, 120)
    picking.delete(id)
    // 次に取り直すまで、もう一度押せないように
    const t = boardState.tickets.find((t) => t.id === id)
    // 返事を待つあいだに、もう先へ進んで見えていれば、戻さない
    if (t?.state === 'candidate') t.state = 'todo'
  } catch (e) {
    picking.set(id, e.status ? e.message : 'Mac につながらなかった。看板が新しくなってもまだ候補なら、もう一度押す')
  }
  boardStamp = ''
  boardTurn++
  drawBoard()
  refresh()
}

function drawBoard() {
  if (!boardState) return
  const all = [...boardState.tickets, ...boardState.loose]
  const n = all.filter((t) => t.state === 'candidate').length
  $('board-title').textContent = n ? `選ぶのを待つ候補 ${n} 件` : '選ぶのを待つ候補は無い'
  // 選べなかったのに候補でなくなったものは、選べたのと見分けが付かないので、人が閉じるまで、わけと今の様子を上に出す
  const failed = [...picking].filter(([id, p]) => typeof p === 'string' && all.find((t) => t.id === id)?.state !== 'candidate')
  const notes = failed.map(([id, why]) => {
    const t = all.find((t) => t.id === id)
    const now = LANES.find(([state]) => state === t?.state)?.[1]
    const close = el('button', { type: 'button', className: 'send', textContent: '閉じる' })
    close.addEventListener('click', () => { picking.delete(id); drawBoard() })
    return el('article', { className: 'ask' }, el('h3', { textContent: titles.get(id) ?? 'チケット' }), el('p', { className: 'error', textContent: why }),
      el('p', { textContent: now ? `いまは「${now}」にある` : 'いまは看板に無い' }), close)
  })
  $('lanes').replaceChildren(...notes, ...LANES.flatMap(([state, name]) => {
    const mine = all.filter((t) => t.state === state)
    return mine.length ? [fold(`lane-${state}`, { className: 'lane' }, el('summary', { textContent: `${name} ${mine.length}` }), ...mine.map(ticket))] : []
  }))
}

// ---- 切り替え

let tab = sessionStorage.getItem('tab') === 'board' ? 'board' : 'home'

function badge(id, n) {
  $(id).textContent = n
  $(id).hidden = !n
}

function turn(to = tab) {
  if (to !== tab) scrollTo(0, 0)
  tab = to
  sessionStorage.setItem('tab', tab)
  for (const t of ['home', 'board']) {
    $(t).hidden = t !== tab
    if (t === tab) $(`tab-${t}`).setAttribute('aria-current', 'page')
    else $(`tab-${t}`).removeAttribute('aria-current')
  }
  $('tabs').hidden = false
}

for (const t of ['home', 'board']) $(`tab-${t}`).addEventListener('click', () => { turn(t); refresh() })

let boardStamp = ''
/** 看板を変えた回数(変える前に頼んだ古い看板で、変えたあとのものを上書きしないように) */
let boardTurn = 0

let stamp = ''
let busy = false

async function refresh() {
  if (busy || document.hidden) return
  busy = true
  try {
    const r = await ask(`/api/state${stamp && `?since=${stamp}`}`)
    if (r.status !== 204) {
      const got = await r.json()
      // 取っているあいだに登録の画面に移っていれば、出さない
      if ($('pair').hidden) {
        show(got.state)
        stamp = got.stamp
      }
    }
    if (tab === 'board' && $('pair').hidden) {
      const turned = boardTurn
      const b = await ask(`/api/board${boardStamp && `?since=${boardStamp}`}`)
      if (b.status !== 204) {
        const got = await b.json()
        if (turned === boardTurn) {
          boardState = got.state
          boardStamp = got.stamp
          drawBoard()
        }
      }
    }
    $('link').hidden = true
    for (const load of [...unread]) load()
  } catch (e) {
    if (e.status === 401) {
      // 断られているあいだに登録し直していれば、新しいものは消さない
      if (localStorage.getItem(TOKEN) !== e.token && localStorage.getItem(TOKEN)) { busy = false; return }
      localStorage.removeItem(TOKEN)
      stamp = ''
      $('link').hidden = true
      if ($('pair').hidden) showPair()
    } else {
      $('link').textContent = e.status ? e.message : 'Mac につながらない。つなぎ直している'
      $('link').hidden = false
    }
  }
  busy = false
}

// QR の番号は `#` の後ろにある。読んだら、履歴に残らないように消す
function readCode() {
  const code = /^#pair=([A-Za-z0-9]+)$/.exec(location.hash)?.[1]
  if (location.hash) history.replaceState(null, '', location.pathname)
  if (!code) return false
  // ホーム画面に置くなら、そこで登録する。番号は1回きりなので、押してから使う
  $('code').value = code
  $('pair-error').hidden = true
  showPair()
  return true
}
if (!readCode()) refresh()
// 同じタブで次の QR を開くと、ページは読み直されない
addEventListener('hashchange', readCode)
setInterval(() => { if ($('pair').hidden) refresh() }, EVERY_MS)
document.addEventListener('visibilitychange', () => { if ($('pair').hidden) refresh() })
