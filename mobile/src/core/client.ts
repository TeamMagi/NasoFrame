import { tr } from '../i18n/tr';
import { isView, type MediaKind, type View } from './captureSet';
import { isConnection, type Connection, type Offer } from './offer';
import type { NativeHeaders, NativeResponse, Transport } from './transport';
import { isHex, isInteger, isLabel, isRecord } from './validation';

export const MAX_CHUNK_SIZE = 4_194_304;
export type Platform = 'ios' | 'android';
export type LinkErrorKind = 'network' | 'pin' | 'timeout' | 'unauthorized' | 'revoked' | 'rejected' | 'quota' | 'conflict' | 'protocol' | 'server';
export interface ErrorInfo {
  code: 'invalid_input' | 'not_found' | 'conflict' | 'timeout' | 'internal';
  message: string;
  stage: string | null;
  file_id: string | null;
  view: View | null;
  retryable: boolean;
}
export interface UploadStatus {
  upload_id: string;
  offset: number;
  chunk_size: number;
  state: 'active' | 'complete' | 'failed';
}
export interface DeviceStatus {
  device_id: string;
  server_id: string;
  state: 'pending' | 'active';
  kind: 'phone';
}
export interface PairResponse extends DeviceStatus {
  token: string;
  state: 'pending';
}
export interface CreateUpload {
  capture_id: string;
  kind: MediaKind;
  view: View | null;
  size: number;
  sha256: string;
}
export interface UploadClient {
  createUpload(input: CreateUpload): Promise<UploadStatus>;
  getUpload(id: string): Promise<UploadStatus>;
  patch(id: string, path: string, offset: number, length: number): Promise<UploadStatus>;
  deleteUpload(id: string): Promise<void>;
  clearCredentials(): void;
}

export class LinkError extends Error {
  readonly retryable: boolean;
  constructor(
    public readonly kind: LinkErrorKind,
    public readonly status?: number,
    retryable = kind === 'network' || kind === 'timeout' || kind === 'server' || kind === 'quota',
    public readonly uploadStatus?: UploadStatus,
    public readonly info?: ErrorInfo,
    public readonly retryAfterMs?: number,
  ) {
    super(tr.errors[kind]);
    this.name = 'LinkError';
    this.retryable = retryable;
  }
}

export function isUploadStatus(value: unknown): value is UploadStatus {
  return isRecord(value) && isHex(value.upload_id, 32) && isInteger(value.offset) &&
    isInteger(value.chunk_size, 1, MAX_CHUNK_SIZE) &&
    (value.state === 'active' || value.state === 'complete' || value.state === 'failed');
}

function json(body: string): unknown {
  try { return JSON.parse(body) as unknown; } catch { throw new LinkError('protocol'); }
}

function errorInfo(body: string): ErrorInfo | undefined {
  let value: unknown;
  try { value = JSON.parse(body) as unknown; } catch { return undefined; }
  if (!isRecord(value) || !['invalid_input', 'not_found', 'conflict', 'timeout', 'internal'].includes(String(value.code)) ||
    typeof value.message !== 'string' || typeof value.retryable !== 'boolean' ||
    (value.stage !== null && typeof value.stage !== 'string') ||
    (value.file_id !== null && typeof value.file_id !== 'string') ||
    (value.view !== null && !isView(value.view))) { return undefined; }
  return value as unknown as ErrorInfo;
}

function nativeError(error: unknown): LinkError {
  if (error instanceof LinkError) { return error; }
  const code = isRecord(error) ? error.code : undefined;
  if (code === 'PIN_MISMATCH') { return new LinkError('pin'); }
  if (code === 'TIMEOUT') { return new LinkError('timeout'); }
  if (code === 'INVALID_ARGUMENT' || code === 'IO') { return new LinkError('protocol'); }
  return new LinkError('network');
}

export class LinkClient implements UploadClient {
  readonly connection: Connection;
  private readonly code?: string;
  private token?: string;
  private deviceId?: string;
  private address?: string;

  constructor(connection: Connection | Offer, private readonly transport: Transport, token?: string, deviceId?: string) {
    if (!isConnection(connection)) { throw new LinkError('protocol'); }
    this.connection = { id: connection.id, addrs: [...connection.addrs], port: connection.port, spki: connection.spki };
    this.code = 'code' in connection ? connection.code : undefined;
    if (token !== undefined) { this.setCredentials(token, deviceId); }
  }

  get connectedAddress(): string | undefined { return this.address; }

  setCredentials(token: string, deviceId?: string): void {
    if (!isHex(token, 64) || (deviceId !== undefined && !isHex(deviceId, 32))) { throw new LinkError('protocol'); }
    this.token = token;
    this.deviceId = deviceId;
  }

  clearCredentials(): void { this.token = undefined; this.deviceId = undefined; }

  private async send(method: string, path: string, body: string | null = null, range?: { path: string; offset: number; length: number }): Promise<NativeResponse> {
    const headers: NativeHeaders = { Accept: 'application/json' };
    if (path !== '/pair') {
      if (!this.token) { throw new LinkError('unauthorized'); }
      headers.Authorization = `Bearer ${this.token}`;
    }
    if (body !== null) { headers['Content-Type'] = 'application/json'; }
    if (range) {
      headers['Content-Type'] = 'application/octet-stream';
      headers['Content-Length'] = String(range.length);
      headers['Upload-Offset'] = String(range.offset);
    }
    const addresses = this.address ? [this.address, ...this.connection.addrs.filter(address => address !== this.address)] : this.connection.addrs;
    let lastError = new LinkError('network');
    for (const address of addresses) {
      const host = address.includes(':') ? `[${address}]` : address;
      const url = `https://${host}:${this.connection.port}/link/v1${path}`;
      let response: NativeResponse;
      try {
        response = range
          ? await this.transport.uploadRange(url, headers, range.path, range.offset, range.length, this.connection.spki, 70_000)
          : await this.transport.request(method, url, headers, body, this.connection.spki, 15_000);
      } catch (error) {
        lastError = nativeError(error);
        // Tek kullanımlık kod sunucuda tüketilmiş olabilir; zaman aşımında pair tekrarlanmaz.
        if (path === '/pair' && lastError.kind === 'timeout') { throw lastError; }
        if (lastError.kind !== 'network' && lastError.kind !== 'timeout') { throw lastError; }
        continue;
      }
      this.address = address;
      if (!isInteger(response.status, 100, 599) || typeof response.body !== 'string') { throw new LinkError('protocol'); }
      if (response.status === 200 || response.status === 204) { return response; }
      if (method === 'PATCH' && response.status === 409) {
        const current = json(response.body);
        if (!isUploadStatus(current)) { throw new LinkError('protocol', 409); }
        throw new LinkError('conflict', 409, false, current);
      }
      const info = errorInfo(response.body);
      const status = response.status;
      const kind: LinkErrorKind = status === 401 ? (path === '/pair' ? 'unauthorized' : 'revoked') :
        status === 403 ? 'rejected' : status === 408 ? 'timeout' :
        status === 429 || status === 507 ? 'quota' : status === 409 ? 'conflict' :
        status >= 500 ? 'server' : 'protocol';
      const retryAfter = Object.entries(response.headers).find(([name]) => name.toLowerCase() === 'retry-after')?.[1];
      const retryAfterMs = retryAfter && /^\d+$/.test(retryAfter) ? Math.min(Number(retryAfter), 86400) * 1000 : undefined;
      throw new LinkError(kind, status, status >= 500 || (info?.retryable ?? (status === 408 || status === 429)), undefined, info, retryAfterMs);
    }
    this.address = undefined;
    throw lastError;
  }

  private device(value: unknown): DeviceStatus {
    if (!isRecord(value) || !isHex(value.device_id, 32) || value.server_id !== this.connection.id ||
      (value.state !== 'pending' && value.state !== 'active') || value.kind !== 'phone' ||
      (this.deviceId !== undefined && this.deviceId !== value.device_id)) { throw new LinkError('protocol'); }
    return value as unknown as DeviceStatus;
  }

  async pair(deviceName: string, platform: Platform): Promise<PairResponse> {
    if (!this.code || !isLabel(deviceName) || (platform !== 'ios' && platform !== 'android')) { throw new LinkError('protocol'); }
    const response = await this.send('POST', '/pair', JSON.stringify({ code: this.code, device_name: deviceName.trim(), platform, kind: 'phone' }));
    if (response.status !== 200) { throw new LinkError('protocol', response.status); }
    const value = json(response.body);
    const device = this.device(value);
    if (!isRecord(value) || !isHex(value.token, 64) || device.state !== 'pending') { throw new LinkError('protocol'); }
    this.setCredentials(value.token, device.device_id);
    return { ...device, state: 'pending', token: value.token };
  }

  async me(): Promise<DeviceStatus> {
    const response = await this.send('GET', '/me');
    if (response.status !== 200) { throw new LinkError('protocol', response.status); }
    return this.device(json(response.body));
  }

  private uploadResponse(response: NativeResponse, id?: string): UploadStatus {
    const value = json(response.body);
    if (response.status !== 200 || !isUploadStatus(value) || (id !== undefined && value.upload_id !== id)) { throw new LinkError('protocol', response.status); }
    return value;
  }

  async createUpload(input: CreateUpload): Promise<UploadStatus> {
    if (!isLabel(input.capture_id) || (input.kind !== 'photo' && input.kind !== 'video') ||
      (input.view !== null && !isView(input.view)) || !isInteger(input.size, 1, input.kind === 'photo' ? 52_428_800 : 2_147_483_648) ||
      !/^[0-9a-fA-F]{64}$/.test(input.sha256)) { throw new LinkError('protocol'); }
    return this.uploadResponse(await this.send('POST', '/uploads', JSON.stringify({
      schema_version: 1, capture_id: input.capture_id, kind: input.kind, view: input.view, size: input.size, sha256: input.sha256,
    })));
  }

  async getUpload(id: string): Promise<UploadStatus> {
    this.validateId(id);
    return this.uploadResponse(await this.send('GET', `/uploads/${id}`), id);
  }

  async patch(id: string, path: string, offset: number, length: number): Promise<UploadStatus> {
    this.validateId(id);
    if (!path.trim() || !isInteger(offset) || !isInteger(length, 1, MAX_CHUNK_SIZE)) { throw new LinkError('protocol'); }
    try {
      return this.uploadResponse(await this.send('PATCH', `/uploads/${id}`, null, { path, offset, length }), id);
    } catch (error) {
      if (error instanceof LinkError && error.uploadStatus && error.uploadStatus.upload_id !== id) { throw new LinkError('protocol', error.status); }
      throw error;
    }
  }

  async deleteUpload(id: string): Promise<void> {
    this.validateId(id);
    const response = await this.send('DELETE', `/uploads/${id}`);
    if (response.status !== 204) { throw new LinkError('protocol', response.status); }
  }

  private validateId(id: string): void { if (!isHex(id, 32)) { throw new LinkError('protocol'); } }
}
