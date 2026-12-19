import { tr } from '../i18n/tr';
import { isHex, isInteger, isRecord } from './validation';

export interface Connection {
  id: string;
  addrs: string[];
  port: number;
  spki: string;
}

export interface Offer extends Connection {
  v: 1;
  code: string;
  exp: number;
}

export type OfferMessageKey = 'offer.invalid' | 'offer.version' | 'offer.expired';

export class OfferError extends Error {
  constructor(public readonly key: OfferMessageKey) {
    super(tr.offer[key === 'offer.version' ? 'version' : key === 'offer.expired' ? 'expired' : 'invalid']);
    this.name = 'OfferError';
  }
}

// atob, Buffer ve TextDecoder gerektirmez; artık bitleri de doğrular.
function decodeBase64Url(value: string): string {
  if (!/^[A-Za-z0-9_-]+$/.test(value) || value.length % 4 === 1) {
    throw new OfferError('offer.invalid');
  }
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  let bits = 0;
  let count = 0;
  let encoded = '';
  for (const char of value) {
    bits = (bits << 6) | alphabet.indexOf(char);
    count += 6;
    if (count >= 8) {
      count -= 8;
      encoded += '%' + ((bits >> count) & 255).toString(16).padStart(2, '0');
    }
    bits &= (1 << count) - 1;
  }
  if (bits !== 0) { throw new OfferError('offer.invalid'); }
  return decodeURIComponent(encoded);
}

function ipv4(value: string): number[] | null {
  const parts = value.split('.');
  if (parts.length !== 4 || parts.some(part => !/^(0|[1-9][0-9]{0,2})$/.test(part) || Number(part) > 255)) {
    return null;
  }
  return parts.map(Number);
}

function localV4(parts: number[]): boolean {
  const [a, b] = parts;
  return a === 10 || a === 127 || (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) || (a === 169 && b === 254);
}

export function isLocalAddress(value: unknown): value is string {
  if (typeof value !== 'string') { return false; }
  const v4 = ipv4(value);
  if (v4) { return localV4(v4); }
  let address = value.toLowerCase();
  if (address.includes('.')) {
    const split = address.lastIndexOf(':');
    const tail = ipv4(address.slice(split + 1));
    if (!tail) { return false; }
    address = address.slice(0, split + 1) + ((tail[0] << 8) | tail[1]).toString(16) + ':' + ((tail[2] << 8) | tail[3]).toString(16);
  }
  if (!/^[0-9a-f:]+$/.test(address) || !address.includes(':')) { return false; }
  const halves = address.split('::');
  if (halves.length > 2) { return false; }
  const left = halves[0] ? halves[0].split(':') : [];
  const right = halves.length === 2 && halves[1] ? halves[1].split(':') : [];
  if ([...left, ...right].some(part => !/^[0-9a-f]{1,4}$/.test(part))) { return false; }
  const missing = 8 - left.length - right.length;
  if ((halves.length === 1 && missing !== 0) || (halves.length === 2 && missing < 1)) { return false; }
  const words = [...left, ...Array<string>(missing).fill('0'), ...right].map(part => parseInt(part, 16));
  if (words.slice(0, 5).every(word => word === 0) && words[5] === 0xffff) {
    return localV4([words[6] >> 8, words[6] & 255, words[7] >> 8, words[7] & 255]);
  }
  return (words.slice(0, 7).every(word => word === 0) && words[7] === 1) ||
    (words[0] & 0xfe00) === 0xfc00 || (words[0] & 0xffc0) === 0xfe80;
}

export function isConnection(value: unknown): value is Connection {
  return isRecord(value) && isHex(value.id, 32) && isInteger(value.port, 1, 65535) &&
    Array.isArray(value.addrs) && value.addrs.length > 0 && value.addrs.every(isLocalAddress) &&
    typeof value.spki === 'string' && /^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$/.test(value.spki);
}

export function parseOffer(text: string): Offer {
  try {
    const match = /^nasoframe:\/\/pair\?d=([A-Za-z0-9_-]+)$/.exec(text);
    if (!match || text.length > 16384) { throw new OfferError('offer.invalid'); }
    const value: unknown = JSON.parse(decodeBase64Url(match[1]));
    if (!isRecord(value)) { throw new OfferError('offer.invalid'); }
    if (value.v !== 1 || 'kind' in value) { throw new OfferError('offer.version'); }
    if (!isConnection(value) || !isHex(value.code, 32) || !isInteger(value.exp, 1)) {
      throw new OfferError('offer.invalid');
    }
    const now = Math.floor(Date.now() / 1000);
    if (value.exp <= now) { throw new OfferError('offer.expired'); }
    // Sunucu kodları 5 dakika yaşar; saat farkı için en çok 1 saat kabul edilir.
    if (value.exp > now + 3600) { throw new OfferError('offer.invalid'); }
    return { v: 1, id: value.id, addrs: [...value.addrs], port: value.port, spki: value.spki, code: value.code, exp: value.exp };
  } catch (error) {
    if (error instanceof OfferError) { throw error; }
    throw new OfferError('offer.invalid');
  }
}
