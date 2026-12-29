// garenne が書く。エージェントが Node から立てるブラウザを、いつも窓なしにする(Playwright・Puppeteer・chrome-devtools-mcp など)。
// 立てる口を1つに絞って差し替えるので、どの道具から、どう頼んでも同じになる。ほかのプログラムには何もしない。
'use strict'
try {
  const names = /\.app\/Contents\/MacOS\/(Google Chrome( Beta| Canary| Dev| for Testing)?|Chromium|Microsoft Edge|Brave Browser)$/
  const firefox = /\.app\/Contents\/MacOS\/(firefox|Nightly)$/
  // Playwright の WebKit は、台本を通して立つ
  const webkit = /(\.app\/Contents\/MacOS\/Playwright|\/pw_run\.sh)$/
  const browser = file => names.test(file) || firefox.test(file) || webkit.test(file)
  // 窓を出す指定は外す(包みの側が勝つ)
  const shows = /^--?(headless(=.*)?|headed|auto-open-devtools-for-tabs|start-maximized|start-fullscreen|kiosk)$/
  // 窓ありで頼まれたものを、窓なしにしたことを残す(<データの置き場>/bin/<印>/ から2つ上)。引数は残さない
  const note = app => {
    try {
      const { appendFileSync } = require('node:fs'), { join } = require('node:path')
      const line = { v: 1, at_ms: Date.now(), session: process.env.GARENNE_SESSION_ID || undefined, what: 'headless', app }
      appendFileSync(join(__dirname, '../../window-gates.jsonl'), JSON.stringify(line) + '\n', { mode: 0o600 })
    } catch {
      // 残せなくても、ブラウザは立てる
    }
  }
  const quiet = (file, args) => {
    if (!browser(file) || !Array.isArray(args) || args.some(a => a === '--version')) return args
    // 引数の頭は、プログラムの名前
    const [name, ...rest] = args
    if (!rest.some(a => /^--?headless(=(?!false$).*)?$/.test(a))) note(require('node:path').basename(file))
    const flag = names.test(file) ? '--headless=new' : firefox.test(file) ? '-headless' : '--headless'
    return [name, flag, ...rest.filter(a => !shows.test(a))]
  }
  const cp = require('node:child_process')
  // 待つほうの口は、別の道を通る
  for (const name of ['spawnSync', 'execFileSync']) {
    const old = cp[name]
    cp[name] = function (file, args, ...rest) {
      if (typeof file === 'string' && browser(file)) {
        if (!Array.isArray(args)) [args, rest] = [[], args === undefined ? rest : [args, ...rest]]
        args = quiet(file, [file, ...args]).slice(1)
      }
      return args === undefined && !rest.length ? old.call(this, file) : old.call(this, file, args, ...rest)
    }
  }
  require('node:module').syncBuiltinESMExports()
  const proto = cp.ChildProcess.prototype
  const spawn = proto.spawn
  proto.spawn = function (options) {
    if (options && typeof options.file === 'string') options = { ...options, args: quiet(options.file, options.args) }
    return spawn.call(this, options)
  }
} catch {
  // 差し替えられなくても、もとのプログラムは動かす
}
