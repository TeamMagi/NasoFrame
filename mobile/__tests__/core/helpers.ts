import { MAX_CHUNK_SIZE, type DeviceStatus, type UploadClient, type UploadStatus } from '../../src/core/client';
import type { Offer } from '../../src/core/offer';
import type { StoredPairingInfo, SecretStore } from '../../src/core/pairing';
import type { NativeResponse, Transport } from '../../src/core/transport';

export const SERVER_ID = '01'.repeat(16);
export const DEVICE_ID = '12'.repeat(16);
export const UPLOAD_ID = '23'.repeat(16);
export const TOKEN = '34'.repeat(32);
export const SHA256 = '45'.repeat(32);

export function offer(overrides: Partial<Offer> = {}): Offer {
  return { v: 1, id: SERVER_ID, port: 47821, addrs: ['192.168.1.2', '10.0.0.2'], spki: 'A'.repeat(43) + '=', code: 'ab'.repeat(16), exp: Math.floor(Date.now() / 1000) + 300, ...overrides };
}

export function offerText(value: unknown = offer()): string {
  const bytes: number[] = [];
  const encoded = encodeURIComponent(JSON.stringify(value));
  for (let i = 0; i < encoded.length; i += 1) {
    if (encoded[i] === '%') {
      bytes.push(parseInt(encoded.slice(i + 1, i + 3), 16));
      i += 2;
    } else { bytes.push(encoded.charCodeAt(i)); }
  }
  return 'nasoframe://pair?d=' + base64Url(bytes);
}

// Node ve tarayıcı kodlayıcılarına ihtiyaç duymayan küçük test yardımcısı.
export function base64Url(bytes: readonly number[]): string {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_';
  let result = '';
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i];
    const b = bytes[i + 1];
    const c = bytes[i + 2];
    result += alphabet[a >> 2] + alphabet[((a & 3) << 4) | ((b ?? 0) >> 4)];
    if (b !== undefined) { result += alphabet[((b & 15) << 2) | ((c ?? 0) >> 6)]; }
    if (c !== undefined) { result += alphabet[c & 63]; }
  }
  return result;
}

export function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve: (value: T) => void = () => {};
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

export function reply(value: unknown, status = 200, headers: Record<string, string> = {}): NativeResponse {
  return { status, headers, body: status === 204 ? '' : JSON.stringify(value) };
}

export function failure(status: number, retryable = status === 408 || status === 429): NativeResponse {
  return reply({ code: status === 409 ? 'conflict' : status === 404 ? 'not_found' : status === 408 ? 'timeout' : status === 500 ? 'internal' : 'invalid_input', message: 'Sabit hata.', stage: null, file_id: null, view: null, retryable }, status);
}

export function uploadStatus(offset = 0, state: UploadStatus['state'] = 'active', upload_id = UPLOAD_ID): UploadStatus {
  return { upload_id, offset, chunk_size: MAX_CHUNK_SIZE, state };
}

export function device(state: DeviceStatus['state'] = 'pending'): DeviceStatus {
  return { device_id: DEVICE_ID, server_id: SERVER_ID, state, kind: 'phone' };
}

export function fakeTransport(): jest.Mocked<Transport> {
  const files = new Map<string, string>();
  let counter = 0;
  return {
    request: jest.fn<ReturnType<Transport['request']>, Parameters<Transport['request']>>().mockResolvedValue(reply(device())),
    uploadRange: jest.fn<ReturnType<Transport['uploadRange']>, Parameters<Transport['uploadRange']>>().mockResolvedValue(reply(uploadStatus(10, 'complete'))),
    sha256File: jest.fn<Promise<string>, [string]>().mockResolvedValue(SHA256),
    fileSize: jest.fn<Promise<number>, [string]>().mockResolvedValue(10),
    deleteFile: jest.fn<Promise<boolean>, [string]>().mockResolvedValue(true),
    readAppFile: jest.fn<Promise<string | null>, [string]>().mockImplementation(async name => files.get(name) ?? null),
    writeAppFile: jest.fn<Promise<void>, [string, string]>().mockImplementation(async (name, text) => { files.set(name, text); }),
    randomHex: jest.fn<Promise<string>, [number]>().mockImplementation(async () => (++counter).toString(16).padStart(32, '0')),
  };
}

export function fakeSecrets(): jest.Mocked<SecretStore> {
  let saved: StoredPairingInfo | null = null;
  return {
    load: jest.fn<Promise<StoredPairingInfo | null>, []>().mockImplementation(async () => saved),
    save: jest.fn<Promise<void>, [StoredPairingInfo]>().mockImplementation(async value => { saved = value; }),
    clear: jest.fn<Promise<void>, []>().mockImplementation(async () => { saved = null; }),
  };
}

export function fakeClient(): jest.Mocked<UploadClient> {
  return {
    createUpload: jest.fn<ReturnType<UploadClient['createUpload']>, Parameters<UploadClient['createUpload']>>().mockResolvedValue(uploadStatus()),
    getUpload: jest.fn<ReturnType<UploadClient['getUpload']>, Parameters<UploadClient['getUpload']>>().mockResolvedValue(uploadStatus()),
    patch: jest.fn<ReturnType<UploadClient['patch']>, Parameters<UploadClient['patch']>>().mockResolvedValue(uploadStatus(10, 'complete')),
    deleteUpload: jest.fn<Promise<void>, [string]>().mockResolvedValue(undefined),
    clearCredentials: jest.fn<void, []>(),
  };
}
