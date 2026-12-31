// The stand-in MCP Apps host's page, as a host such as claude.ai does it:
// it lists the model-visible tools, calls one, and renders a tool's UI resource for each of its
// calls in a sandbox proxy on another origin, acting as the host side of the MCP Apps bridge.
//
// Every request declares the UI capability and clientInfo {"name": "salsa-apps-host",
// "version": "46"}. `window.__host` has `call(tool, args)` and `opened()`, for the e2e tests.
// `?no-webcodecs=1` makes the proxy delete `window.VideoDecoder` before the view's HTML.
// `?theme=dark` (or `light`) is the host's theme: the page is drawn in it, each view is told it
// (`hostContext.theme`), and `window.__host.theme(t)` changes it, telling every view
// (`ui/notifications/host-context-changed`).

const PROXY = document.body.dataset.proxyOrigin;
const NO_WEBCODECS = new URLSearchParams(location.search).get('no-webcodecs') === '1';
/** The host's theme, `light` or `dark`, or null: a host that names none. */
let theme = ['light', 'dark'].includes(new URLSearchParams(location.search).get('theme')) ? new URLSearchParams(location.search).get('theme') : null;
/** What tells each view shown of a change of the host's context. */
const told = new Set();
function drawTheme() {
  if (theme === null) delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
}
drawTheme();
const UI = { mimeTypes: ['text/html;profile=mcp-app'] };
const META = {
  'io.modelcontextprotocol/protocolVersion': '2026-07-28',
  'io.modelcontextprotocol/clientCapabilities': { extensions: { 'io.modelcontextprotocol/ui': UI } },
  'io.modelcontextprotocol/clientInfo': { name: 'salsa-apps-host', version: '46' },
};

let nextId = 1;
/** The tools by name, from tools/list. */
const tools = new Map();
/** The UI resources read, by URI: `{html, csp}`. */
const resources = new Map();
const opened = [];

/** One JSON-RPC request to the server, through this host's /mcp. */
async function rpc(method, params = {}, more = {}) {
  const response = await fetch('/mcp', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: nextId++, method, params: { ...params, _meta: { ...META, ...more } } }),
  });
  const text = await response.text();
  let message;
  try {
    message = JSON.parse(text);
  } catch {
    throw new Error(`${method} answered ${response.status}: ${text.slice(0, 300)}`);
  }
  if (message.error) {
    const e = new Error(message.error.message);
    e.code = message.error.code;
    throw e;
  }
  return message.result;
}

function visibility(tool) {
  return tool?._meta?.ui?.visibility ?? ['model', 'app'];
}

/** A result's summary line: its last text item. */
function lineOf(result) {
  const content = Array.isArray(result?.content) ? result.content : [];
  for (let i = content.length - 1; i >= 0; i--) if (content[i].type === 'text') return content[i].text;
  return '';
}

async function resource(uri) {
  if (!resources.has(uri)) {
    const read = await rpc('resources/read', { uri });
    const c = read.contents[0];
    resources.set(uri, { html: c.text, csp: c._meta?.ui?.csp ?? {} });
  }
  return resources.get(uri);
}

/** Calls `name` with `args` as the model would, and shows the call: its line, its JSON, and the
 * tool's UI resource if it has one. Resolves with the result. */
async function call(name, args) {
  const li = document.createElement('li');
  li.className = 'call';
  li.dataset.tool = name;
  const head = document.createElement('div');
  const title = document.createElement('strong');
  title.textContent = `${name} ${JSON.stringify(args)}`;
  const remove = document.createElement('button');
  remove.type = 'button';
  remove.className = 'call-remove';
  remove.textContent = 'Remove';
  head.append(title, ' ', remove);
  const line = document.createElement('div');
  line.className = 'call-line';
  const json = document.createElement('pre');
  json.className = 'call-json';
  li.append(head, line, json);
  document.getElementById('calls').prepend(li);
  let result;
  try {
    // The tests read each call's JSON. A tool with a view is called as any host calls it: its view
    // has to get what it reads unasked.
    const linked = typeof tools.get(name)?._meta?.ui?.resourceUri === 'string';
    result = await rpc('tools/call', { name, arguments: args }, linked ? {} : { 'salsa/structuredContent': true });
  } catch (e) {
    line.textContent = `error ${e.code ?? ''}: ${e.message}`;
    remove.addEventListener('click', () => li.remove());
    throw e;
  }
  line.textContent = lineOf(result);
  json.textContent = JSON.stringify(result.structuredContent ?? null, null, 2);
  const uri = tools.get(name)?._meta?.ui?.resourceUri;
  let view = null;
  if (typeof uri === 'string') view = await render(li, uri, args, result);
  remove.addEventListener('click', async () => {
    if (view !== null) await view.teardown();
    li.remove();
  });
  return result;
}

/** Renders the UI resource `uri` for a call, in a sandbox proxy, and bridges it. */
async function render(li, uri, args, result) {
  const { html, csp } = await resource(uri);
  const iframe = document.createElement('iframe');
  iframe.className = 'call-view';
  iframe.src = `${PROXY}/sandbox.html?csp=${encodeURIComponent(JSON.stringify(csp))}`;
  li.append(iframe);
  const pending = new Map();
  let id = 1_000_000;
  const post = (m) => iframe.contentWindow?.postMessage(m, PROXY);
  const respond = (rid, body) => post({ jsonrpc: '2.0', id: rid, ...body });
  const onMessage = async (event) => {
    if (event.source !== iframe.contentWindow || event.origin !== PROXY) return;
    const m = event.data;
    if (!m || m.jsonrpc !== '2.0') return;
    if (m.method === 'ui/notifications/sandbox-proxy-ready') {
      post({ jsonrpc: '2.0', method: 'ui/notifications/sandbox-resource-ready', params: { html, noWebcodecs: NO_WEBCODECS } });
      return;
    }
    if ('id' in m && !('method' in m)) {
      const p = pending.get(m.id);
      if (p) {
        pending.delete(m.id);
        p(m);
      }
      return;
    }
    switch (m.method) {
      case 'ui/initialize':
        respond(m.id, {
          result: {
            protocolVersion: '2026-01-26',
            hostInfo: { name: 'salsa-apps-host', version: '46' },
            hostCapabilities: { openLinks: {}, serverTools: {}, serverResources: {} },
            hostContext: { displayMode: 'inline', ...(theme === null ? {} : { theme }) },
          },
        });
        return;
      case 'ui/notifications/initialized':
        post({ jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: args } });
        post({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: result });
        return;
      case 'tools/call': {
        const name = m.params?.name;
        if (!visibility(tools.get(name)).includes('app')) {
          respond(m.id, { error: { code: -32602, message: `Unknown tool: ${name}` } });
          return;
        }
        try {
          respond(m.id, { result: await rpc('tools/call', { name, arguments: m.params?.arguments ?? {} }) });
        } catch (e) {
          respond(m.id, { error: { code: e.code ?? -32603, message: e.message } });
        }
        return;
      }
      case 'resources/read':
        try {
          respond(m.id, { result: await rpc('resources/read', { uri: m.params?.uri }) });
        } catch (e) {
          respond(m.id, { error: { code: e.code ?? -32603, message: e.message } });
        }
        return;
      case 'ui/open-link': {
        const url = String(m.params?.url ?? '');
        opened.push(url);
        const item = document.createElement('li');
        item.className = 'opened';
        item.textContent = url;
        document.getElementById('opened').append(item);
        window.open(url, '_blank');
        respond(m.id, { result: {} });
        return;
      }
      case 'ui/notifications/size-changed':
        iframe.style.height = `${Math.max(50, Number(m.params?.height) || 0)}px`;
        return;
      default:
        if ('id' in m) respond(m.id, { error: { code: -32601, message: `${m.method} isn't served` } });
    }
  };
  window.addEventListener('message', (event) => void onMessage(event));
  const tell = (context) => post({ jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: context });
  told.add(tell);
  return {
    // ui/resource-teardown: the view answers once it closed what it holds (at most 2 s).
    async teardown() {
      const tid = id++;
      await Promise.race([
        new Promise((resolve) => {
          pending.set(tid, resolve);
          post({ jsonrpc: '2.0', id: tid, method: 'ui/resource-teardown', params: {} });
        }),
        new Promise((resolve) => setTimeout(resolve, 2000)),
      ]);
      told.delete(tell);
      iframe.remove();
    },
  };
}

async function start() {
  const list = await rpc('tools/list');
  const select = document.getElementById('tool');
  for (const t of list.tools) {
    tools.set(t.name, t);
    if (!visibility(t).includes('model')) continue;
    const option = document.createElement('option');
    option.value = t.name;
    option.textContent = t.name;
    select.append(option);
  }
  document.getElementById('call').addEventListener('click', () => {
    let args;
    try {
      args = JSON.parse(document.getElementById('args').value || '{}');
    } catch (e) {
      alert(`The arguments aren't JSON: ${e.message}`);
      return;
    }
    void call(select.value, args).catch(() => {});
  });
  document.body.dataset.ready = 'true';
}

window.__host = {
  call: (tool, args) => call(tool, args),
  opened: () => [...opened],
  theme(to) {
    theme = to;
    drawTheme();
    for (const tell of told) tell({ theme: to });
  },
};

// A host that can't list the tools says why in its page: the server isn't running, or the
// proxy couldn't run `salsa-dev` (see serve.ts's --dev-bin).
start().catch((e) => {
  const error = document.getElementById('error');
  error.textContent = `This host can't reach Salsa's MCP server: ${e.message}`;
  error.hidden = false;
});
