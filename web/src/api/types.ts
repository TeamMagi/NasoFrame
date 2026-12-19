import type { CaptureValidation, ErrorInfo, JobRequest, JobStatusResponse, ProgressEvent, UploadInfo } from '../contracts';
import { isRecord, objectOf } from '../contracts/examples';

export interface HealthResponse {
  status: 'ok';
  api_version: 1;
  seat_protocol: number;
  schema_version: 1;
}

const hasHealthFields = objectOf<HealthResponse>({
  status: (value): value is 'ok' => value === 'ok',
  api_version: (value): value is 1 => value === 1,
  seat_protocol: (value): value is number => typeof value === 'number' && Number.isInteger(value) && value >= 1,
  schema_version: (value): value is 1 => value === 1,
});

export function isHealthResponse(value: unknown): value is HealthResponse {
  // OpenAPI HealthResponse şeması additionalProperties: false ile ek alanları yasaklar.
  return hasHealthFields(value) && isRecord(value) && Object.keys(value).length === 4;
}

export type ApiErrorKind = 'http' | 'network' | 'protocol' | 'aborted';

export class ApiError extends Error {
  readonly kind: ApiErrorKind;
  readonly status: number | null;
  readonly info: ErrorInfo | null;
  readonly retryable: boolean;

  constructor(kind: ApiErrorKind, message = 'API isteği başarısız.', status: number | null = null, info: ErrorInfo | null = null) {
    super(message);
    this.name = 'ApiError';
    this.kind = kind;
    this.status = status;
    this.info = info;
    this.retryable = info?.retryable ?? kind === 'network';
  }
}

export interface SubscribeOptions {
  signal?: AbortSignal;
  onError?: (error: ApiError) => void;
  /** İlk bağlantıdan sonraki deneme sayısı; varsayılan 5. */
  maxReconnects?: number;
}

export interface CreatedJob {
  jobId: string;
  location: string | null;
  status: JobStatusResponse;
}

export interface PairingResponse { uri: string; svg: string; expires_at: number }
export interface DeviceInfo {
  id: string; name: string; platform: 'ios' | 'android' | 'windows' | 'macos';
  kind: 'phone' | 'seat'; state: 'pending' | 'active'; created_at: number; last_seen_at: number; address: string | null;
}
const timestamp = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
export function isPairingResponse(value: unknown): value is PairingResponse {
  return isRecord(value) && Object.keys(value).length === 3 && typeof value.uri === 'string' && value.uri.startsWith('nasoframe://pair?d=') && typeof value.svg === 'string' && timestamp(value.expires_at);
}
export function isDeviceInfo(value: unknown): value is DeviceInfo {
  return isRecord(value) && Object.keys(value).length === 8 && typeof value.id === 'string'
    && typeof value.name === 'string' && (value.platform === 'ios' || value.platform === 'android' || value.platform === 'windows' || value.platform === 'macos')
    && (value.kind === 'phone' || value.kind === 'seat') && (value.state === 'pending' || value.state === 'active')
    && timestamp(value.created_at) && timestamp(value.last_seen_at) && (value.address === null || typeof value.address === 'string');
}

export interface ApiClient {
  startPairing(kind?: 'phone', signal?: AbortSignal): Promise<PairingResponse>;
  listDevices(signal?: AbortSignal): Promise<DeviceInfo[]>;
  approveDevice(id: string, signal?: AbortSignal): Promise<void>;
  revokeDevice(id: string, signal?: AbortSignal): Promise<void>;
  health(signal?: AbortSignal): Promise<HealthResponse>;
  listUploads(signal?: AbortSignal): Promise<UploadInfo[]>;
  /** Raporu henüz olmayan queued/running işte null; bulunamayan raporda 404 hatası. */
  getValidation(jobId: string, signal?: AbortSignal): Promise<CaptureValidation | null>;
  createJob(request: JobRequest, signal?: AbortSignal): Promise<CreatedJob>;
  getJob(jobId: string, signal?: AbortSignal): Promise<JobStatusResponse>;
  cancelJob(jobId: string, signal?: AbortSignal): Promise<JobStatusResponse>;
  getGlb(jobId: string, signal?: AbortSignal): Promise<ArrayBuffer>;
  /** Terminal olay, 204 veya kullanıcı iptaliyle çözülür. */
  subscribe(jobId: string, onEvent: (event: ProgressEvent) => void, options?: SubscribeOptions): Promise<void>;
}
