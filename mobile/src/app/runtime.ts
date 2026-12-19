import { captureCompletion, createCaptureSet, setPhoto, setVideo, type CaptureSet, type View } from '../core/captureSet';
import { LinkClient, LinkError } from '../core/client';
import { PairingMachine, keychainSecretStore, type PairingInfo, type SecretStore } from '../core/pairing';
import { nativeTransport, type Transport } from '../core/transport';
import { UploadQueue, type QueueInput, type QueueSnapshot } from '../core/uploadQueue';
import { isLabel, isRecord } from '../core/validation';
import { clinicalViews, tr } from '../i18n/tr';

export type Route = 'pairing' | 'home' | 'capture' | 'queue' | 'settings';
export interface Receipt { id: string; view: View | null; kind: 'photo' | 'video' }
export interface AppSnapshot {
  ready: boolean; route: Route; info: PairingInfo | null; deviceName: string;
  connection: 'checking' | 'connected' | 'disconnected'; queue: QueueSnapshot;
  receipts: Receipt[]; draft: CaptureSet | null; error: string | null;
}
const queueFile = 'upload-queue-v1.json';
const draftFile = 'capture-draft-v1.json';
const preferencesFile = 'phone-preferences-v1.json';
const emptyQueue: QueueSnapshot = { status: 'idle', items: [] };

// Yerel dosya yolları yalnız özel depoda tutulur; ekrana ve günlüğe verilmez.
export class AppRuntime {
  readonly pairing: PairingMachine;
  private client: LinkClient | null = null;
  private queue: UploadQueue | null = null;
  private work: Promise<void> = Promise.resolve();
  private unsubscribeQueue?: () => void;
  private readonly listeners = new Set<() => void>();
  private transferred = new Set<string>();
  private mediaPaths = new Set<string>();
  private foreground = true;
  private clearing = false;
  private state: AppSnapshot = {
    ready: false, route: 'pairing', info: null, deviceName: tr.ui.defaultDeviceName,
    connection: 'checking', queue: emptyQueue, receipts: [], draft: null, error: null,
  };

  constructor(readonly transport: Transport = nativeTransport(), private readonly secrets: SecretStore = keychainSecretStore()) {
    this.pairing = new PairingMachine(transport, secrets);
  }
  get snapshot(): AppSnapshot { return this.state; }
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  private update(change: Partial<AppSnapshot>) {
    this.state = { ...this.state, ...change };
    this.listeners.forEach(listener => listener());
  }
  report(error: unknown) {
    this.update({ error: error instanceof LinkError ? error.message : tr.errors.storage });
  }
  clearError() { this.update({ error: null }); }

  async initialize() {
    try {
      this.client = await this.pairing.restore();
      const preferences = await this.transport.readAppFile(preferencesFile);
      if (preferences) {
        const value: unknown = JSON.parse(preferences);
        if (isRecord(value) && isLabel(value.deviceName)) { this.update({ deviceName: value.deviceName }); }
      }
      if (this.client && this.pairing.snapshot.status === 'paired') {
        this.update({ info: this.pairing.snapshot.info, route: 'home' });
      }
      // Eşleşme kaldırıldıktan sonra kapanmışsa da bekleyen yerel dosyalar temizlenebilir.
      const savedQueue = await this.transport.readAppFile(queueFile);
      if (this.client) {
        await this.attachQueue();
      } else if (savedQueue) {
        const value: unknown = JSON.parse(savedQueue);
        if (isRecord(value) && Array.isArray(value.items)) {
          for (const item of value.items) {
            if (isRecord(item) && typeof item.path === 'string') { await this.transport.deleteFile(item.path); }
          }
        }
        await this.transport.writeAppFile(queueFile, JSON.stringify({ version: 1, blocked: false, items: [] }));
      }
      const abandoned = await this.transport.readAppFile(draftFile);
      if (abandoned) {
        const paths: unknown = JSON.parse(abandoned);
        if (Array.isArray(paths)) {
          const queued = new Set(this.queue?.snapshot.items.map(item => item.path));
          for (const path of paths) {
            if (typeof path === 'string' && !queued.has(path)) { await this.transport.deleteFile(path); }
          }
        }
        await this.transport.writeAppFile(draftFile, '[]');
      }
      this.update({ ready: true });
      if (this.client) { void this.refreshConnection(); this.startQueue(); }
    } catch (error) { this.update({ ready: true }); this.report(error); }
  }

  private async attachQueue() {
    if (!this.client) { return; }
    this.unsubscribeQueue?.();
    this.queue = new UploadQueue(this.client, this.transport, this.secrets);
    await this.queue.initialize();
    this.unsubscribeQueue = this.queue.subscribe(queue => {
      const removed = this.state.queue.items.filter(previous => previous.state === 'complete' && !queue.items.some(item => item.id === previous.id));
      this.update({ queue, receipts: [...this.state.receipts, ...removed.map(({ id, view, kind }) => ({ id, view, kind }))].slice(-40) });
      if (queue.status === 'blocked') {
        this.client = null;
        this.update({ info: null, route: 'pairing', connection: 'disconnected' });
      }
    });
  }
  async finishPairing() {
    if (this.pairing.snapshot.status !== 'paired' || !this.pairing.client) { return; }
    this.queue?.stop();
    await this.work;
    this.client = this.pairing.client;
    if (this.queue) { await this.queue.resumeAfterPairing(this.client); }
    else { await this.attachQueue(); }
    this.update({ info: this.pairing.snapshot.info, route: 'home', connection: 'connected', error: null });
    this.startQueue();
  }
  navigate(route: Route) { this.update({ route, error: null }); }
  async refreshConnection(): Promise<boolean> {
    const client = this.client;
    if (!client || this.clearing) { return false; }
    this.update({ connection: 'checking' });
    try {
      const me = await client.me();
      if (client !== this.client || this.clearing) { return false; }
      this.update({ connection: me.state === 'active' ? 'connected' : 'disconnected' });
      return me.state === 'active';
    } catch (error) {
      if (client !== this.client || this.clearing) { return false; }
      this.update({ connection: 'disconnected' });
      if (error instanceof LinkError && ['unauthorized', 'revoked', 'rejected'].includes(error.kind)) {
        this.queue?.stop();
        await this.secrets.clear();
        client.clearCredentials();
        this.client = null;
        this.update({ info: null, route: 'pairing' });
      }
      return false;
    }
  }
  setForeground(active: boolean) {
    this.foreground = active;
    if (!active) { this.queue?.stop(); }
    else {
      void this.refreshConnection();
      void this.work.then(() => this.startQueue());
    }
  }
  private startQueue() {
    if (this.foreground && this.client && this.queue && !this.clearing) {
      this.work = this.queue.start().catch(error => this.report(error));
    }
  }
  async retryQueue(id?: string) {
    this.queue?.stop();
    await this.work;
    if (!this.queue || !this.client) { return; }
    try { await this.queue.retryFailed(id); }
    finally { this.startQueue(); }
  }
  async discardQueued(id: string) {
    this.queue?.stop();
    await this.work;
    if (!this.queue || !this.client) { return; }
    try { await this.queue.discard(id); }
    finally { this.startQueue(); }
  }
  async saveDeviceName(name: string) {
    if (!isLabel(name)) { throw new Error(tr.ui.invalidName); }
    await this.transport.writeAppFile(preferencesFile, JSON.stringify({ deviceName: name.trim() }));
    this.update({ deviceName: name.trim() });
  }
  async newCapture() {
    if (!(await this.refreshConnection())) { this.update({ error: tr.ui.sameWifi }); return; }
    const draft = this.state.draft ?? await createCaptureSet(this.transport);
    this.update({ draft, route: 'capture', error: null });
  }
  async trackMedia(path: string) {
    this.mediaPaths.add(path);
    await this.transport.writeAppFile(draftFile, JSON.stringify([...this.mediaPaths]));
  }
  async deleteMedia(path: string) {
    if (!this.transferred.has(path)) { await this.transport.deleteFile(path); }
    this.mediaPaths.delete(path);
    await this.transport.writeAppFile(draftFile, JSON.stringify([...this.mediaPaths]));
  }
  async acceptPhoto(view: View, path: string) {
    if (!this.state.draft) { return; }
    const previous = this.state.draft.photos[view];
    if (previous && previous !== path) { await this.deleteMedia(previous); }
    this.update({ draft: setPhoto(this.state.draft, view, path) });
  }
  async acceptVideo(path: string, duration: number) {
    if (!this.state.draft) { return; }
    const previous = this.state.draft.video;
    if (previous && previous.path !== path) { await this.deleteMedia(previous.path); }
    this.update({ draft: setVideo(this.state.draft, path, duration) });
  }
  async submitCapture() {
    const draft = this.state.draft;
    if (!draft || !captureCompletion(draft).complete || !this.queue) { throw new Error(tr.errors.capture); }
    const inputs: QueueInput[] = clinicalViews.flatMap(view => {
      const path = draft.photos[view.id];
      return path ? [{ path, kind: 'photo' as const, view: view.id, capture_id: draft.capture_id }] : [];
    });
    if (draft.video) { inputs.push({ path: draft.video.path, kind: 'video', view: null, capture_id: draft.capture_id }); }
    this.queue.stop();
    await this.work;
    for (const input of inputs) {
      await this.queue.enqueue(input);
      this.transferred.add(input.path);
    }
    this.update({ draft: null, route: 'queue' });
    this.mediaPaths.clear();
    this.transferred.clear();
    await this.transport.writeAppFile(draftFile, '[]');
    this.startQueue();
  }
  async discardCapture() {
    for (const path of [...this.mediaPaths]) { await this.deleteMedia(path); }
    this.transferred.clear();
    this.update({ draft: null, route: 'home' });
  }
  async unpair() {
    this.clearing = true;
    this.queue?.stop();
    try {
      await this.work;
      await this.secrets.clear();
      this.client?.clearCredentials();
      this.client = null;
      for (const path of new Set([...this.mediaPaths, ...(this.queue?.snapshot.items.map(item => item.path) ?? [])])) {
        await this.transport.deleteFile(path);
      }
      await this.transport.writeAppFile(queueFile, JSON.stringify({ version: 1, blocked: false, items: [] }));
      await this.transport.writeAppFile(draftFile, '[]');
      this.unsubscribeQueue?.();
      this.queue = null;
      this.mediaPaths.clear(); this.transferred.clear();
      this.update({ info: null, draft: null, route: 'pairing', queue: emptyQueue, receipts: [], connection: 'disconnected', error: null });
    } finally { this.clearing = false; }
  }
  dispose() { this.queue?.stop(); this.pairing.cancel(); this.unsubscribeQueue?.(); }
}
