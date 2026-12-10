/** Kakao media URLs are often plain http and not CORS/hotlink friendly; route them through the gateway. */
export function mediaUrl(url: string, downloadName?: string): string {
  if (!url) return '';
  const secure = url.replace(/^http:/, 'https:');
  const name = downloadName ? `&name=${encodeURIComponent(downloadName)}` : '';
  return `/media?url=${encodeURIComponent(secure)}${name}`;
}
