import { tr } from '../i18n/tr';
import { isView, type MediaKind, type View } from './captureSet';
import { LinkError, MAX_CHUNK_SIZE, isUploadStatus, type LinkErrorKind, type UploadClient, type UploadStatus } from './client';
import type { SecretStore } from './pairing';
import type { Transport } from './transport';
import { isHex, isInteger, isLabel, isRecord } from './validation';

export type QueueItemState = 'queued' | 'uploading' | 'waiting' | 'complete' | 'failed';
export type QueueError = LinkErrorKind | 'storage' | 'uploadFailed';
export interface QueueInput { path: string; kind: MediaKind; view: View | null; capture_id: string }
export interface QueueItem extends QueueInput {
  id: string;
  size: number;
  sha256: string;
  upload_id: string | null;
  offset: number;
  chunk_size: number;
  state: QueueItemState;
  restarts: number;
  recreate: boolean;
  error?: QueueError;
}
export interface QueueSnapshot {
  status: 'idle' | 'running' | 'waiting' | 'paused' | 'blocked' | 'error';
  items: Array<QueueItem & { percent: number }>;
  error?: QueueError;
}
export interface QueueOptions {
  fileName?: string;
  sleep?: (ms: number) => Promise<void>;
}

class QueueStorageError extends Error { constructor() { super(tr.errors.storage); } }
class UploadFailedError extends Error { constructor() { super(tr.errors.uploadFailed); } }

function validInput(value: unknown): value is QueueInput {
  return isRecord(value) && typeof value.path === 'string' && value.path.trim().length > 0 &&
    (value.kind === 'photo' || value.kind === 'video') && (value.view === null || isView(value.view)) && isLabel(value.capture_id);
}

function validItem(value: unknown): value is QueueItem {
  return validInput(value) && isRecord(value) && isHex(value.id, 32) &&
    isInteger(value.size, 1, value.kind === 'photo' ? 52_428_800 : 2_147_483_648) && isHex(value.sha256, 64) &&
    (value.upload_id === null || isHex(value.upload_id, 32)) && isInteger(value.offset, 0, value.size) &&
    isInteger(value.chunk_size, 1, MAX_CHUNK_SIZE) && isInteger(value.restarts, 0, 1) && typeof value.recreate === 'boolean' &&
    ['queued', 'uploading', 'waiting', 'complete', 'failed'].includes(String(value.state)) &&
    (value.state !== 'complete' || (value.offset === value.size && value.upload_id !== null)) &&
    // Açık yeniden denemede recreate=true iken otomatik deneme sayacı sıfır olabilir.
    (!value.recreate || value.upload_id !== null);
}

export class UploadQueue {
  private items: QueueItem[] = [];
  private blocked = false;
  private status: QueueSnapshot['status'] = 'idle';
  private error?: QueueError;
  private readonly listeners = new Set<(event: QueueSnapshot) => void>();
  private serial: Promise<void> = Promise.resolve();
  private initialized?: Promise<void>;
  private work: Promise<void> | null = null;
  private stopRequested = false;
  private interruptWait?: () => void;
  private readonly fileName: string;

  constructor(
    private client: UploadClient,
    private readonly transport: Transport,
    private readonly secrets: Pick<SecretStore, 'clear'>,
    private readonly options: QueueOptions = {},
  ) {
    this.fileName = options.fileName ?? 'upload-queue-v1.json';
    if (!/^[a-z0-9_.-]+$/.test(this.fileName)) { throw new LinkError('protocol'); }
  }

  get snapshot(): QueueSnapshot {
    return { status: this.status, error: this.error, items: this.items.map(item => ({ ...item, percent: item.offset / item.size * 100 })) };
  }

  subscribe(listener: (event: QueueSnapshot) => void): () => void {
    this.listeners.add(listener);
    listener(this.snapshot);
    return () => { this.listeners.delete(listener); };
  }

  private emit(): void {
    for (const listener of this.listeners) {
      try { listener(this.snapshot); } catch { /* Görünüm hatası dosya aktarımını durdurmaz. */ }
    }
  }

  private exclusive<T>(action: () => Promise<T>): Promise<T> {
    const result = this.serial.then(action);
    this.serial = result.then(() => {}, () => {});
    return result;
  }

  async initialize(): Promise<void> {
    if (!this.initialized) {
      this.initialized = this.exclusive(async () => {
        let text: string | null;
        try { text = await this.transport.readAppFile(this.fileName); } catch { throw new QueueStorageError(); }
        if (text === null) { return; }
        let value: unknown;
        try { value = JSON.parse(text) as unknown; } catch { throw new LinkError('protocol'); }
        if (!isRecord(value) || value.version !== 1 || typeof value.blocked !== 'boolean' ||
          !Array.isArray(value.items) || !value.items.every(validItem)) { throw new LinkError('protocol'); }
        const ids = new Set(value.items.map(item => item.id));
        const paths = new Set(value.items.map(item => item.path));
        if (ids.size !== value.items.length || paths.size !== value.items.length) { throw new LinkError('protocol'); }
        this.items = value.items.map(item => ({ ...item, state: item.state === 'uploading' || item.state === 'waiting' ? 'queued' : item.state }));
        this.blocked = value.blocked;
        if (this.blocked) { this.status = 'blocked'; }
        this.emit();
      });
    }
    return this.initialized;
  }

  private async persist(): Promise<void> {
    try {
      await this.transport.writeAppFile(this.fileName, JSON.stringify({ version: 1, blocked: this.blocked, items: this.items }));
    } catch { throw new QueueStorageError(); }
    this.emit();
  }

  async enqueue(input: QueueInput): Promise<QueueItem> {
    await this.initialize();
    if (!validInput(input)) { throw new LinkError('protocol'); }
    return this.exclusive(async () => {
      const existing = this.items.find(item => item.path === input.path);
      if (existing) {
        if (existing.capture_id !== input.capture_id || existing.kind !== input.kind || existing.view !== input.view) { throw new LinkError('conflict'); }
        return { ...existing };
      }
      let size: number;
      let sha256: string;
      let id: string;
      try {
        size = await this.transport.fileSize(input.path);
        sha256 = (await this.transport.sha256File(input.path)).toLowerCase();
        id = await this.transport.randomHex(16);
      } catch { throw new QueueStorageError(); }
      if (!isInteger(size, 1, input.kind === 'photo' ? 52_428_800 : 2_147_483_648) || !isHex(sha256, 64) ||
        !isHex(id, 32) || this.items.some(item => item.id === id)) { throw new LinkError('protocol'); }
      const item: QueueItem = { ...input, id, size, sha256, upload_id: null, offset: 0, chunk_size: MAX_CHUNK_SIZE, state: 'queued', restarts: 0, recreate: false };
      this.items.push(item);
      try { await this.persist(); } catch (error) { this.items.pop(); throw error; }
      return { ...item };
    });
  }

  async start(): Promise<void> {
    await this.initialize();
    if (this.work) { return this.work; }
    if (this.blocked) { this.status = 'blocked'; this.emit(); return; }
    this.stopRequested = false;
    this.error = undefined;
    this.work = this.run().finally(() => { this.work = null; });
    return this.work;
  }

  stop(): void { this.stopRequested = true; this.interruptWait?.(); }

  // Yalnız açık kullanıcı isteği kalıcı hatanın otomatik yeniden deneme sınırını sıfırlar.
  async retryFailed(id?: string): Promise<void> {
    await this.initialize();
    await this.exclusive(async () => {
      const selected = this.items.filter(item => item.state === 'failed' && (id === undefined || item.id === id));
      const previous = selected.map(item => ({ ...item }));
      const previousStatus = this.status;
      const previousError = this.error;
      for (const item of selected) {
        Object.assign(item, { state: 'queued', restarts: 0, recreate: item.upload_id !== null, error: undefined });
      }
      this.error = this.items.find(item => item.state === 'failed')?.error;
      if (!this.work && !this.blocked) { this.status = this.error ? 'error' : 'paused'; }
      try { await this.persist(); } catch (error) {
        selected.forEach((item, index) => { Object.assign(item, previous[index]); });
        this.status = previousStatus;
        this.error = previousError;
        throw error;
      }
    });
  }

  // Devam eden aktarımı durdurur; çağıran kalan öğeleri start ile sürdürebilir.
  async discard(id: string): Promise<void> {
    await this.initialize();
    this.stop();
    await this.work;
    await this.exclusive(async () => {
      const index = this.items.findIndex(item => item.id === id);
      if (index < 0) { return; }
      const item = this.items[index];
      if (item.upload_id && item.state !== 'complete') {
        try { await this.client.deleteUpload(item.upload_id); }
        catch (error) { if (!(error instanceof LinkError && error.status === 404)) { throw error; } }
      }
      try { await this.transport.deleteFile(item.path); } catch { throw new QueueStorageError(); }
      const previousStatus = this.status;
      const previousError = this.error;
      this.items.splice(index, 1);
      this.error = this.items.find(entry => entry.state === 'failed')?.error;
      if (!this.blocked) { this.status = this.error ? 'error' : this.items.length ? 'paused' : 'idle'; }
      try { await this.persist(); } catch (error) {
        this.items.splice(index, 0, item);
        this.status = previousStatus;
        this.error = previousError;
        throw error;
      }
    });
  }

  async resumeAfterPairing(client: UploadClient): Promise<void> {
    await this.initialize();
    if (this.work) { throw new LinkError('conflict'); }
    await this.exclusive(async () => {
      this.client = client;
      this.blocked = false;
      this.error = undefined;
      for (const item of this.items) {
        if (item.state === 'complete') { continue; }
        Object.assign(item, { upload_id: null, offset: 0, state: 'queued', restarts: 0, recreate: false, error: undefined });
      }
      this.status = 'paused';
      await this.persist();
    });
  }

  private async wait(ms: number): Promise<void> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let wake: () => void = () => {};
    const interrupted = new Promise<void>(resolve => { wake = resolve; });
    this.interruptWait = wake;
    try {
      await Promise.race([
        this.options.sleep ? this.options.sleep(ms) : new Promise<void>(resolve => { timer = setTimeout(resolve, ms); }),
        interrupted,
      ]);
    } finally {
      if (timer !== undefined) { clearTimeout(timer); }
      this.interruptWait = undefined;
    }
  }

  private async run(): Promise<void> {
    this.status = 'running';
    this.emit();
    try {
      while (!this.stopRequested && this.items.length > 0) {
        const item = this.items.find(entry => entry.state !== 'failed');
        if (!item) { break; }
        try { await this.upload(item); }
        catch (error) {
          if (error instanceof LinkError && (error.kind === 'unauthorized' || error.kind === 'revoked')) {
            this.blocked = true;
            this.stopRequested = true;
            this.status = 'blocked';
            this.error = error.kind;
            this.client.clearCredentials();
            // Depo yazımı başarısız olsa bile gizli eşleştirmeyi silmeyi dene.
            try { await this.exclusive(() => this.persist()); }
            finally { await this.secrets.clear(); }
          } else {
            this.error = error instanceof UploadFailedError ? 'uploadFailed' : error instanceof LinkError ? error.kind : 'storage';
            await this.exclusive(async () => {
              if (!(error instanceof QueueStorageError) && item.state !== 'complete') {
                item.state = 'failed';
                item.error = this.error;
                await this.persist();
              }
            });
            if (error instanceof QueueStorageError || item.state === 'complete') { throw error; }
          }
        }
      }
      const failed = this.items.find(item => item.state === 'failed');
      this.error = this.blocked ? this.error : failed ? failed.error ?? 'uploadFailed' : undefined;
      this.status = this.blocked ? 'blocked' : this.stopRequested ? 'paused' : failed ? 'error' : 'idle';
    } catch (error) {
      this.status = this.blocked ? 'blocked' : 'error';
      this.error = this.error ?? (error instanceof LinkError ? error.kind : 'storage');
    }
    this.emit();
  }

  private async applyStatus(item: QueueItem, status: UploadStatus): Promise<void> {
    if (!isUploadStatus(status) || (item.upload_id !== null && item.upload_id !== status.upload_id) ||
      status.offset > item.size || (status.state === 'complete' && status.offset !== item.size) ||
      (status.state === 'active' && status.offset === item.size)) { throw new LinkError('protocol'); }
    await this.exclusive(async () => {
      item.upload_id = status.upload_id;
      item.offset = status.offset;
      item.chunk_size = status.chunk_size;
      item.state = status.state === 'complete' ? 'complete' : 'uploading';
      await this.persist();
    });
    if (status.state === 'failed') {
      if (item.restarts >= 1) { throw new UploadFailedError(); }
      await this.exclusive(async () => {
        item.restarts += 1;
        item.recreate = true;
        item.state = 'queued';
        await this.persist();
      });
    }
  }

  private async upload(item: QueueItem): Promise<void> {
    let refresh = item.upload_id !== null;
    let failures = 0;
    let staleCount = 0;
    while (!this.stopRequested) {
      if (item.state === 'complete') {
        // complete önce kalıcılaşır; silme sırasında kapanırsa açılışta yalnız temizlik yapılır.
        try { await this.transport.deleteFile(item.path); } catch { throw new QueueStorageError(); }
        await this.exclusive(async () => {
          const index = this.items.indexOf(item);
          this.items.splice(index, 1);
          try { await this.persist(); } catch (error) { this.items.splice(index, 0, item); throw error; }
        });
        return;
      }
      try {
        if (item.recreate && item.upload_id) {
          try { await this.client.deleteUpload(item.upload_id); }
          catch (error) { if (!(error instanceof LinkError && error.status === 404)) { throw error; } }
          await this.exclusive(async () => {
            item.upload_id = null;
            item.offset = 0;
            item.recreate = false;
            item.state = 'queued';
            await this.persist();
          });
          refresh = false;
        }
        let status: UploadStatus;
        let patched = false;
        let expectedOffset: number | undefined;
        if (!item.upload_id) {
          status = await this.client.createUpload({ capture_id: item.capture_id, kind: item.kind, view: item.view, size: item.size, sha256: item.sha256 });
        } else if (refresh) {
          status = await this.client.getUpload(item.upload_id);
        } else {
          patched = true;
          const length = Math.min(MAX_CHUNK_SIZE, item.chunk_size, item.size - item.offset);
          expectedOffset = item.offset + length;
          status = await this.client.patch(item.upload_id, item.path, item.offset, length);
        }
        if (patched && status.offset !== expectedOffset) { throw new LinkError('protocol'); }
        const previousOffset = item.offset;
        const creating = item.upload_id === null;
        await this.applyStatus(item, status);
        refresh = false;
        if (patched || creating || status.offset > previousOffset || status.state === 'complete') { failures = 0; }
        staleCount = 0;
        this.status = 'running';
      } catch (error) {
        if (error instanceof LinkError && error.kind === 'conflict' && error.uploadStatus) {
          if (error.uploadStatus.state === 'active' && error.uploadStatus.offset === item.offset && ++staleCount > 1) { throw new LinkError('protocol'); }
          await this.applyStatus(item, error.uploadStatus);
          refresh = false;
          continue;
        }
        if (error instanceof LinkError && error.status === 404 && item.upload_id && !item.recreate) {
          await this.exclusive(async () => { item.upload_id = null; item.offset = 0; await this.persist(); });
          refresh = false;
          continue;
        }
        if (!(error instanceof LinkError) || !error.retryable ||
          !['network', 'timeout', 'quota', 'server'].includes(error.kind)) { throw error; }
        this.status = 'waiting';
        await this.exclusive(async () => { item.state = 'waiting'; await this.persist(); });
        const delay = error.retryAfterMs ?? Math.min(1000 * 2 ** Math.min(failures, 5), 30_000);
        failures += 1;
        await this.wait(delay);
        refresh = item.upload_id !== null;
      }
    }
  }
}
