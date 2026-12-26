// Reads and presses in the installed app, through the debugging port that verify-open-with-installer.ps1 gives WebView2.
//   tabs <port> [--text <part of the page text>] <name.pdf>...   waits for a window with exactly these PDFs as tabs and no open dialog
//   press <port> <label>                                         presses the one enabled button with this label
//   state <port>                                                 prints what each page shows, for the log of a failed case; never fails
const [action, port, ...rest] = process.argv.slice(2);
const end = Date.now() + 90_000;

const seenPage = `({ tabs: [...document.querySelectorAll('button[aria-label^="Close "]')].map(item => item.getAttribute('aria-label')).filter(label => label.endsWith('.pdf')).sort(), dialog: !!document.querySelector('dialog[open]'), text: document.body.innerText })`;

async function evaluate(expression) {
  const pages = (await (await fetch(`http://127.0.0.1:${port}/json`, { signal: AbortSignal.timeout(5000) })).json()).filter(item => item.type === 'page');
  const answers = await Promise.allSettled(pages.map(page => new Promise((resolve, reject) => {
    const socket = new WebSocket(page.webSocketDebuggerUrl);
    const stop = (settle, value) => { clearTimeout(late); socket.close(); settle(value); };
    const late = setTimeout(() => stop(reject, new Error('no answer')), 5000);
    socket.onerror = () => stop(reject, new Error('no connection'));
    socket.onopen = () => socket.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, returnByValue: true } }));
    socket.onmessage = event => { const { result } = JSON.parse(event.data); result?.result && !result.exceptionDetails ? stop(resolve, result.result.value) : stop(reject, new Error('no value')); };
  })));
  return answers.filter(answer => answer.status === 'fulfilled').map(answer => answer.value);
}

async function until(attempt) {
  let last = 'nothing';
  while (Date.now() < end) {
    try { last = await attempt(); if (last === true) return; } catch (error) { last = error.message; }
    await new Promise(resolve => setTimeout(resolve, 300));
  }
  throw new Error(`Timed out: ${action}. Last seen: ${last}`);
}

if (!/^\d+$/.test(port ?? '')) throw new Error('Give a port.');
if (action === 'tabs') {
  const text = rest[0] === '--text' ? rest.splice(0, 2)[1] : '';
  if (!rest.length) throw new Error('Give the names.');
  const wanted = JSON.stringify(rest.map(name => `Close ${name}`).sort());
  await until(async () => {
    const seen = await evaluate(seenPage);
    return seen.some(page => JSON.stringify(page.tabs) === wanted && !page.dialog && page.text.includes(text))
      || seen.map(page => `${page.tabs.length} tabs, dialog ${page.dialog}, text ${page.text.includes(text)}, page: ${page.text.replace(/\s+/g, ' ').slice(0, 600)}`).join('; ') || 'no page';
  });
} else if (action === 'press') {
  await until(async () => (await evaluate(`(() => { const found = [...document.querySelectorAll('button')].filter(item => (item.getAttribute('aria-label') ?? item.textContent).trim() === ${JSON.stringify(rest[0])}); if (found.length !== 1 || found[0].disabled) return found.length + ' buttons, or disabled'; found[0].click(); return true; })()`))[0] ?? 'no page');
} else if (action === 'state') {
  const seen = await evaluate(seenPage).catch(error => [`no answer: ${error.message}`]);
  console.log(`PAGE at ${port}: ${seen.map(page => page.tabs ? `tabs ${page.tabs.join(', ') || 'none'}; dialog ${page.dialog}; ${page.text.replace(/\s+/g, ' ').slice(0, 600)}` : page).join(' | ') || 'no page answers'}`);
} else throw new Error('Unknown action.');
console.log(`PAGE ${action} ok`);
