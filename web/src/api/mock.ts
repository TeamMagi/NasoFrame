import type { CaptureValidation, ErrorCode, ErrorInfo, GeometryResult, JobRequest, JobStatusResponse, ProgressEvent, StageKind, UploadInfo, ViewLabel } from '../contracts';
import { arrayOf, isCaptureValidation, isJobRequest, isUploadInfo } from '../contracts/examples';
import { ApiError } from './types';
import type { ApiClient, DeviceInfo, SubscribeOptions } from './types';

const stages: StageKind[] = ['ingest', 'perceive', 'fit', 'refine', 'texture', 'package'];
const views: ViewLabel[] = ['front', 'left_oblique', 'right_oblique', 'left_profile', 'right_profile', 'basal'];
type Listener = { send: (event: ProgressEvent) => void; close: () => void };
type Entry = { request: JobRequest; status: JobStatusResponse; listeners: Set<Listener>; cancel: boolean };

function failure(status: number, code: ErrorCode, message: string, retryable = false): ApiError {
  const info: ErrorInfo = { code, message, stage: null, file_id: null, view: null, retryable };
  return new ApiError('http', message, status, info);
}
function terminal(status: JobStatusResponse): boolean {
  return status.state === 'succeeded' || status.state === 'failed' || status.state === 'cancelled';
}
function resultFor(id: string, request: JobRequest): GeometryResult {
  return {
    schema_version: 1, job_id: id, template_hash: '8c4f72924c1aded7', glb_file_id: 'fixture-glb', rig_file_id: 'fixture-rig',
    rig_vertex_count: 4034, glb_to_rig_vertex: Array.from({ length: 4034 }, (_, i) => i),
    scale: { factor: 1, sigma_rel: 0, source: 'ipd_prior', estimated: true },
    measurements: { nose_length_mm: 50, tip_projection_mm: 25, alar_width_mm: 35, nasofrontal_angle_deg: 130, nasolabial_angle_deg: 100, dorsal_deviation_mm: 0 },
    used_views: request.media.map(({ file_id, view }) => ({ file_id, view })), skipped_views: [],
  };
}

export function createMockApi(options: { loadGlb: () => Promise<ArrayBuffer>; stepMs?: number; stageSteps?: number; randomId?: () => string; now?: () => number }): ApiClient & { reset(): void } {
  const jobs = new Map<string, Entry>();
  const finished: string[] = [];
  const devices: DeviceInfo[] = [];
  let pairingTimer: ReturnType<typeof setTimeout> | undefined;
  const now = options.now ?? Date.now;
  const uploads: UploadInfo[] = [...views.map((view): UploadInfo => ({
    id: `upload:${view}`, file_id: `fake:upload:${view}`, kind: 'photo', view,
    size: 1024, capture_id: 'fake:capture', device_name: 'Klinik telefonu (örnek)',
    completed_at: Math.floor(now() / 1000), bound: false,
  })), {
    id: 'upload:video', file_id: 'fake:upload:video', kind: 'video', view: null,
    size: 4096, capture_id: 'fake:capture', device_name: 'Klinik telefonu (örnek)',
    completed_at: Math.floor(now() / 1000), bound: false,
  }];
  const randomId = options.randomId ?? (() => crypto.randomUUID());
  const stepMs = options.stepMs ?? 400;
  const steps = typeof options.stageSteps === 'number' && Number.isFinite(options.stageSteps) ? Math.max(1, Math.floor(options.stageSteps)) : 4;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let active: Entry | undefined;
  let stageIndex = 0;
  let step = 0;
  const copy = (status: JobStatusResponse): JobStatusResponse => structuredClone(status);
  function get(id: string): Entry {
    const entry = jobs.get(id);
    if (!entry) throw failure(404, 'not_found', 'İş bulunamadı.');
    return entry;
  }
  function snapshot(entry: Entry, message: string | null): ProgressEvent {
    const { schema_version, job_id, state, stage, stage_progress, error } = entry.status;
    return structuredClone({ schema_version, job_id, state, stage, stage_progress, error, message, at_unix_ms: now() });
  }
  function publish(entry: Entry, message: string | null) {
    for (const listener of [...entry.listeners]) listener.send(snapshot(entry, message));
    if (terminal(entry.status)) for (const listener of [...entry.listeners]) listener.close();
  }
  function finish(entry: Entry, state: 'succeeded' | 'failed' | 'cancelled', message: string) {
    entry.status.state = state;
    finished.push(entry.status.job_id);
    while (finished.length > 128) {
      const oldest = finished.shift();
      if (oldest !== undefined) jobs.delete(oldest);
    }
    if (active === entry) active = undefined;
    publish(entry, message);
    schedule();
  }
  function schedule() {
    if (timer !== undefined || active || ![...jobs.values()].some((entry) => entry.status.state === 'queued')) return;
    timer = setTimeout(() => {
      timer = undefined;
      active = [...jobs.values()].find((entry) => entry.status.state === 'queued');
      if (!active) return;
      stageIndex = 0; step = 0;
      active.status.state = 'running';
      publish(active, 'İş başladı.');
      if (!active) return;
      timer = setTimeout(tick, stepMs);
    }, 0);
  }
  function tick() {
    timer = undefined;
    const entry = active;
    if (!entry) return;
    if (entry.cancel) { finish(entry, 'cancelled', 'İş iptal edildi.'); return; }
    const stage = stages[stageIndex];
    if (stage === undefined) return;
    entry.status.stage = stage;
    entry.status.stage_progress = step / steps;
    publish(entry, null);
    if (active !== entry) return;
    if (entry.cancel) { finish(entry, 'cancelled', 'İş iptal edildi.'); return; }
    if (stage === 'perceive' && step > 0 && entry.request.media.some((media) => media.file_id === 'fake:no_face')) {
      entry.status.error = { code: 'no_face', message: 'Yüz bulunamadı.', stage: 'perceive', file_id: null, view: null, retryable: false };
      finish(entry, 'failed', 'İş başarısız oldu.'); return;
    }
    if (step === steps) {
      stageIndex += 1; step = 0;
      if (stageIndex === stages.length) {
        entry.status.result = resultFor(entry.status.job_id, entry.request);
        finish(entry, 'succeeded', 'İş tamamlandı.'); return;
      }
    } else step += 1;
    timer = setTimeout(tick, stepMs);
  }
  function checkSignal(signal?: AbortSignal) {
    if (signal?.aborted) throw new ApiError('aborted', 'İstek iptal edildi.');
  }
  return {
    async startPairing(_kind, signal) {
      checkSignal(signal);
      if (pairingTimer !== undefined) clearTimeout(pairingTimer);
      const expires_at = Math.floor(now() / 1000) + 120;
      pairingTimer = setTimeout(() => {
        const timestamp = Math.floor(now() / 1000);
        devices.push({ id: crypto.randomUUID().replaceAll('-', ''), name: 'Klinik telefonu (örnek)', platform: 'android', kind: 'phone', state: 'pending', created_at: timestamp, last_seen_at: timestamp, address: null });
        pairingTimer = undefined;
      }, 3000);
      const offer = { v: 1, id: '0'.repeat(32), port: 47821, addrs: ['127.0.0.1'], spki: `${'A'.repeat(43)}=`, code: crypto.randomUUID().replaceAll('-', ''), exp: expires_at };
      return { uri: `nasoframe://pair?d=${btoa(JSON.stringify(offer)).replaceAll('+', '-').replaceAll('/', '_').replaceAll('=', '')}`, svg: '', expires_at };
    },
    async listDevices(signal) { checkSignal(signal); return structuredClone(devices); },
    async approveDevice(id, signal) {
      checkSignal(signal); const device = devices.find((item) => item.id === id);
      if (!device) throw failure(404, 'not_found', 'Cihaz bulunamadı.');
      device.state = 'active';
    },
    async revokeDevice(id, signal) {
      checkSignal(signal); const index = devices.findIndex((item) => item.id === id);
      if (index < 0) throw failure(404, 'not_found', 'Cihaz bulunamadı.');
      devices.splice(index, 1);
    },
    async health(signal) { checkSignal(signal); return { status: 'ok', api_version: 1, seat_protocol: 1, schema_version: 1 }; },
    async listUploads(signal) {
      checkSignal(signal);
      if (!arrayOf(isUploadInfo)(uploads)) throw new ApiError('protocol', 'Yükleme listesi API sözleşmesine uymuyor.');
      return structuredClone(uploads);
    },
    async getValidation(id, signal) {
      checkSignal(signal);
      const entry = get(id);
      if (!terminal(entry.status)) return null;
      if (entry.status.state !== 'succeeded') throw failure(404, 'not_found', 'Doğrulama raporu bulunamadı.');
      const first = entry.request.media[0];
      const report: CaptureValidation = {
        schema_version: 1,
        photos: entry.request.media.map((media) => ({
          file_id: media.file_id, source: media.kind === 'photo' ? 'photo' : 'video_frame',
          width: 640, height: 480, exif_orientation: 1, intrinsics: null,
          intrinsics_source: null, requested_view: media.view, detected_view: media.view,
          yaw_deg: null, pitch_deg: null, roll_deg: null,
        })),
        issues: [{ code: 'hair_occlusion', severity: 'warning', message: 'Sentetik örnekte saç örtmesi uyarısı.',
          view: first?.view ?? null, file_id: first?.file_id ?? null }],
      };
      if (!isCaptureValidation(report)) throw new ApiError('protocol', 'Doğrulama raporu API sözleşmesine uymuyor.');
      return report;
    },
    async createJob(request, signal) {
      checkSignal(signal);
      if (!isJobRequest(request)) throw failure(400, 'invalid_input', 'Geçersiz iş isteği.');
      if ([...jobs.values()].filter((entry) => !terminal(entry.status)).length >= 32) throw failure(503, 'internal', 'Kuyruk dolu, biraz sonra yeniden deneyin.', true);
      const id = randomId();
      if (jobs.has(id)) throw failure(503, 'internal', 'İş kimliği oluşturulamadı.', true);
      const status: JobStatusResponse = { schema_version: 1, job_id: id, state: 'queued', stage: null, stage_progress: null, error: null, result: null };
      jobs.set(id, { request: structuredClone(request), status, listeners: new Set(), cancel: false });
      schedule();
      return { jobId: id, location: `/v1/jobs/${encodeURIComponent(id)}`, status: copy(status) };
    },
    async getJob(id, signal) { checkSignal(signal); return copy(get(id).status); },
    async cancelJob(id, signal) {
      checkSignal(signal);
      const entry = get(id);
      if (terminal(entry.status)) throw failure(409, 'conflict', 'İşin durumu bu işleme izin vermiyor.');
      if (entry.status.state === 'queued') finish(entry, 'cancelled', 'İş iptal edildi.');
      else entry.cancel = true;
      return copy(entry.status);
    },
    async getGlb(id, signal) {
      checkSignal(signal);
      const entry = get(id);
      if (entry.status.state !== 'succeeded') {
        const pending = !terminal(entry.status);
        throw failure(409, 'conflict', pending ? 'İş sonucu henüz hazır değil.' : 'İşin durumu bu işleme izin vermiyor.', pending);
      }
      const glb = await options.loadGlb();
      checkSignal(signal);
      return glb;
    },
    async subscribe(id: string, onEvent: (event: ProgressEvent) => void, subscription: SubscribeOptions = {}) {
      if (subscription.signal?.aborted) return;
      const entry = get(id);
      return new Promise<void>((resolve, reject) => {
        let closed = false;
        const close = () => {
          if (closed) return;
          closed = true; entry.listeners.delete(listener);
          subscription.signal?.removeEventListener('abort', close); resolve();
        };
        const listener: Listener = { close, send: (event) => {
          if (closed) return;
          try { onEvent(event); } catch (error) { reject(error); close(); }
        } };
        entry.listeners.add(listener);
        subscription.signal?.addEventListener('abort', close, { once: true });
        listener.send(snapshot(entry, null));
        if (terminal(entry.status) || subscription.signal?.aborted) close();
      });
    },
    reset() {
      if (pairingTimer !== undefined) clearTimeout(pairingTimer);
      pairingTimer = undefined; devices.length = 0;
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined; active = undefined;
      for (const entry of jobs.values()) for (const listener of [...entry.listeners]) listener.close();
      jobs.clear(); finished.length = 0;
    },
  };
}


