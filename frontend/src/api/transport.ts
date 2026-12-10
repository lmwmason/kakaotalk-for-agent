// Web transport: replaces Tauri IPC. Same-origin only; the gateway enforces auth.

// Each tab talks to one server-side Kakao session ("slot"). Open `/?slot=work` and
// `/?slot=personal` in two tabs to use two of your own accounts at once.
export const slot = (() => {
  const picked = new URLSearchParams(location.search).get('slot');
  if (picked) sessionStorage.setItem('kakaotalk-web-slot', picked);

  return sessionStorage.getItem('kakaotalk-web-slot') ?? 'default';
})();

// `?agent=<token>` unlocks `agent-*` slots (owner's AI agent). Kept per tab and removed from the address bar.
const agent = (() => {
  const picked = new URLSearchParams(location.search).get('agent');
  if (picked) {
    sessionStorage.setItem('kakaotalk-web-agent', picked);
    const url = new URL(location.href);
    url.searchParams.delete('agent');
    history.replaceState(null, '', url);
  }

  return sessionStorage.getItem('kakaotalk-web-agent');
})();
export const agentHeaders: Record<string, string> = agent ? { 'X-KakaoTalk-Web-Agent': agent } : {};

/** Shows backend failures on screen (click to dismiss); otherwise they only reach the console. */
export function reportError(cmd: string, detail: unknown) {
  const text = `${cmd}: ${typeof detail === 'string' ? detail : JSON.stringify(detail)}`;
  console.error(text);

  const banner = document.createElement('div');
  banner.textContent = text.slice(0, 1200);
  Object.assign(banner.style, {
    position: 'fixed', left: '0', right: '0', top: '0', zIndex: '99999',
    padding: '10px 14px', background: '#7a1f1f', color: '#fff',
    font: '12px/1.4 monospace', whiteSpace: 'pre-wrap', cursor: 'pointer',
  });
  banner.onclick = () => banner.remove();
  document.body.append(banner);
  setTimeout(() => banner.remove(), 30000);
}

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  const [plugin, name] = cmd.replace(/^plugin:/, '').split('|');

  const res = await fetch(`/rpc/${plugin}/${name}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-KakaoTalk-Web-Slot': slot, ...agentHeaders },
    body: JSON.stringify(args),
  });

  // Access cookie missing/expired: reload so the server shows the access-code page.
  if (res.status === 401) {
    location.reload();
    throw new Error('unauthorized');
  }

  const body = await res.json();
  if (!res.ok) {
    reportError(cmd, body);
    throw body;
  }

  return body as T;
}

/** Server-pushed events. Reconnects with a short delay; callers just iterate. */
export async function* eventStream<T>(): AsyncGenerator<T> {
  const queue: T[] = [];
  let wake: (() => void) | null = null;
  let socket = null as WebSocket | null; // assigned inside connect(); `as` stops TS narrowing it to `never`
  let closed = false;

  const connect = () => {
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    socket = new WebSocket(`${proto}://${location.host}/events?slot=${encodeURIComponent(slot)}${agent ? `&agent=${encodeURIComponent(agent)}` : ''}`);

    socket.onmessage = (msg) => {
      queue.push(JSON.parse(msg.data));
      wake?.();
    };
    socket.onclose = () => {
      if (!closed) setTimeout(connect, 2000);
    };
  };

  connect();

  try {
    while (true) {
      if (queue.length === 0) await new Promise<void>((resolve) => { wake = resolve; });
      wake = null;

      while (queue.length > 0) yield queue.shift() as T;
    }
  } finally {
    closed = true;
    socket?.close();
  }
}
