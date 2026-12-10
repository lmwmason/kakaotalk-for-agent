import { Chatlog } from './client';
import { agentHeaders, reportError, slot } from './transport';

const MAX_BYTES = 100 * 1024 * 1024;

function imageSize(file: File): Promise<{ w: number; h: number } | null> {
  if (!/^image\/(jpeg|png|gif|webp)$/.test(file.type)) return Promise.resolve(null);

  return new Promise((resolve) => {
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => { URL.revokeObjectURL(url); resolve({ w: img.naturalWidth, h: img.naturalHeight }); };
    img.onerror = () => { URL.revokeObjectURL(url); resolve(null); };
    img.src = url;
  });
}

/** Uploads an image or file to a channel through the gateway and returns the posted chat. */
export async function uploadFile(channelId: string, file: File): Promise<Chatlog | null> {
  if (file.size === 0 || file.size > MAX_BYTES) {
    reportError('upload', `file must be between 1 byte and ${MAX_BYTES / 1024 / 1024} MB`);
    return null;
  }

  const size = await imageSize(file);
  const query = new URLSearchParams({ channel: channelId, name: file.name || 'file' });
  if (size) { query.set('w', String(size.w)); query.set('h', String(size.h)); }

  try {
    const res = await fetch(`/upload?${query}`, {
      method: 'POST',
      headers: { 'X-KakaoTalk-Web-Slot': slot, ...agentHeaders },
      body: file,
    });
    if (res.status === 401) { location.reload(); return null; }

    const body = await res.json();
    if (!res.ok) { reportError('upload', body); return null; }

    return body as Chatlog;
  } catch (err) {
    reportError('upload', String(err));
    return null;
  }
}
