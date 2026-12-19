import { tr } from '../i18n/tr';
import { LinkClient, LinkError, type Platform } from './client';
import { isConnection, OfferError, parseOffer, type Connection, type Offer } from './offer';
import type { Transport } from './transport';
import { isHex, isRecord } from './validation';

export interface PairingInfo extends Connection {
  device_id: string;
}

export interface StoredPairingInfo extends PairingInfo {
  token: string;
}

export interface SecretStore {
  load(): Promise<StoredPairingInfo | null>;
  save(info: StoredPairingInfo): Promise<void>;
  clear(): Promise<void>;
}

export function isPairingInfo(value: unknown): value is StoredPairingInfo {
  return isRecord(value) && isConnection(value) && isHex(value.device_id, 32) && isHex(value.token, 64);
}

export function keychainSecretStore(): SecretStore {
  const service = 'com.nasoframe.capture.pairing.v1';
  const keychain = () => import('react-native-keychain');
  return {
    async load() {
      const api = await keychain();
      const entry = await api.getGenericPassword({ service });
      if (!entry) { return null; }
      let value: unknown;
      try { value = JSON.parse(entry.password) as unknown; } catch { value = null; }
      if (!isPairingInfo(value)) {
        await api.resetGenericPassword({ service });
        return null;
      }
      return value;
    },
    async save(info) {
      if (!isPairingInfo(info)) { throw new Error(tr.errors.storage); }
      const api = await keychain();
      const result = await api.setGenericPassword('phone', JSON.stringify(info), {
        service,
        accessible: api.ACCESSIBLE.WHEN_UNLOCKED_THIS_DEVICE_ONLY,
      });
      if (!result) { throw new Error(tr.errors.storage); }
    },
    async clear() { await (await keychain()).resetGenericPassword({ service }); },
  };
}

export type PairingState =
  | { status: 'idle' }
  | { status: 'pairing'; offer: Omit<Offer, 'code'> }
  | { status: 'waiting'; expiresAt: number }
  | { status: 'paired'; info: PairingInfo }
  | { status: 'rejected' | 'expired' }
  | { status: 'error'; error: LinkError | OfferError };

export interface PairingOptions {
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
}

export class PairingMachine {
  private state: PairingState = { status: 'idle' };
  private readonly listeners = new Set<(state: PairingState) => void>();
  private cancelCurrent?: () => void;
  private readonly now: () => number;
  private readonly sleep: (ms: number) => Promise<void>;
  private pairedClient: LinkClient | null = null;

  constructor(private readonly transport: Transport, private readonly secrets: SecretStore, options: PairingOptions = {}) {
    this.now = options.now ?? Date.now;
    this.sleep = options.sleep ?? (ms => new Promise(resolve => setTimeout(resolve, ms)));
  }

  get snapshot(): PairingState { return this.state; }
  get client(): LinkClient | null { return this.pairedClient; }

  subscribe(listener: (state: PairingState) => void): () => void {
    this.listeners.add(listener);
    listener(this.state);
    return () => { this.listeners.delete(listener); };
  }

  private emit(state: PairingState): void {
    this.state = state;
    for (const listener of this.listeners) {
      // Bir ekranın hatası eşleştirme işlemini bozmamalı.
      try { listener(state); } catch { /* Diğer abonelere bildirim sürer. */ }
    }
  }

  private publicInfo(info: PairingInfo): PairingInfo {
    return { id: info.id, addrs: [...info.addrs], port: info.port, spki: info.spki, device_id: info.device_id };
  }

  async restore(): Promise<LinkClient | null> {
    const info = await this.secrets.load();
    if (!info) { return null; }
    if (!isPairingInfo(info)) { await this.secrets.clear(); throw new LinkError('protocol'); }
    this.pairedClient = new LinkClient(info, this.transport, info.token, info.device_id);
    this.emit({ status: 'paired', info: this.publicInfo(info) });
    return this.pairedClient;
  }

  cancel(): void { this.cancelCurrent?.(); }

  async run(text: string, deviceName: string, platform: Platform): Promise<PairingState> {
    if (this.cancelCurrent) { throw new LinkError('protocol'); }
    const cancelled = Symbol();
    const expired = Symbol();
    let client: LinkClient | undefined;
    let rejectEnd: (reason: unknown) => void = () => {};
    const end = new Promise<never>((_, reject) => { rejectEnd = reject; });
    this.cancelCurrent = () => rejectEnd(cancelled);
    const within = <T>(operation: Promise<T>): Promise<T> => Promise.race([operation, end]);
    try {
      const offer = parseOffer(text);
      if (this.now() >= offer.exp * 1000) { throw expired; }
      this.emit({ status: 'pairing', offer: {
        v: offer.v, id: offer.id, addrs: [...offer.addrs], port: offer.port, spki: offer.spki, exp: offer.exp,
      } });
      client = new LinkClient(offer, this.transport);
      const pair = await within(client.pair(deviceName, platform));
      // Kod pair çağrısında tüketilir; masaüstü onayının ayrı bir 10 dakika ömrü vardır.
      const deadline = this.now() + 600_000;
      const checkTime = () => { if (this.now() >= deadline) { throw expired; } };
      this.emit({ status: 'waiting', expiresAt: deadline / 1000 });
      while (true) {
        await within(this.sleep(Math.max(0, Math.min(2000, deadline - this.now()))));
        try {
          const me = await within(client.me());
          if (me.state === 'active') {
            const info: StoredPairingInfo = { ...client.connection, device_id: pair.device_id, token: pair.token };
            await this.secrets.save(info);
            this.pairedClient = client;
            this.emit({ status: 'paired', info: this.publicInfo(info) });
            return this.state;
          }
          checkTime();
        } catch (error) {
          if (error instanceof LinkError && (error.kind === 'network' || error.kind === 'timeout')) { checkTime(); continue; }
          throw error;
        }
      }
    } catch (error) {
      client?.clearCredentials();
      if (error === cancelled) { this.emit({ status: 'idle' }); }
      else if (error === expired || (error instanceof OfferError && error.key === 'offer.expired')) { this.emit({ status: 'expired' }); }
      else if (error instanceof LinkError && (error.kind === 'revoked' || error.kind === 'rejected')) { this.emit({ status: 'rejected' }); }
      else { this.emit({ status: 'error', error: error instanceof LinkError || error instanceof OfferError ? error : new LinkError('protocol') }); }
      return this.state;
    } finally {
      this.cancelCurrent = undefined;
    }
  }
}

// Sıradan uygulama dosyalarına belirteç yazılmamasını sağlayan tek saklama sözleşmesi.
export function pairingInfoFromJson(text: string): StoredPairingInfo | null {
  try {
    const value: unknown = JSON.parse(text);
    return isRecord(value) && isPairingInfo(value) ? value : null;
  } catch { return null; }
}
