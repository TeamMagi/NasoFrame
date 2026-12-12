import type { ProgressEvent } from '../contracts';
import { isErrorInfo, isJobStatusResponse, isProgressEvent, isRecord } from '../contracts/examples';
import type { Guard } from '../contracts/examples';
import { createSseParser } from './sse';
import { ApiError, isHealthResponse } from './types';
import type { ApiClient, SubscribeOptions } from './types';

const MAX_RETRY_MS = 60_000;

function normalizeError(error: unknown, signal?: AbortSignal): ApiError {
  if (error instanceof ApiError) return error;
  if (signal?.aborted || (isRecord(error) && error.name === 'AbortError')) {
    return new ApiError('aborted', 'İstek iptal edildi.');
  }
  return new ApiError('network', 'Sunucuyla bağlantı kurulamadı veya bağlantı kesildi.');
}

function waitForReconnect(milliseconds: number, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const finish = () => {
      clearTimeout(timer);
      signal.removeEventListener('abort', finish);
      resolve();
    };
    const timer = setTimeout(finish, milliseconds);
    signal.addEventListener('abort', finish, { once: true });
  });
}

export function createHttpApi(options: {
  baseUrl: string;
  fetch?: typeof fetch;
  getToken?: () => string | null;
  reconnectDelayMs?: number;
}): ApiClient {
  const fetcher = options.fetch ?? globalThis.fetch.bind(globalThis);
  const baseUrl = options.baseUrl.replace(/\/+$/, '');
  const jobPath = (jobId: string) => `/v1/jobs/${encodeURIComponent(jobId)}`;

  function headers(accept: string, json = false): Headers {
    const result = new Headers({ Accept: accept });
    if (json) result.set('Content-Type', 'application/json');
    const token = options.getToken?.();
    if (token) result.set('Authorization', `Bearer ${token}`);
    return result;
  }

  async function request(path: string, init: RequestInit): Promise<Response> {
    try {
      return await fetcher(`${baseUrl}${path}`, init);
    } catch (error) {
      throw normalizeError(error, init.signal ?? undefined);
    }
  }

  async function httpError(response: Response, signal?: AbortSignal): Promise<ApiError> {
    let value: unknown = null;
    try {
      value = await response.json();
    } catch (error) {
      const normalized = normalizeError(error, signal);
      if (normalized.kind === 'aborted') throw normalized;
      // Hata gövdesi okunamazsa da HTTP durum kodu korunur.
    }
    const info = isErrorInfo(value) ? value : null;
    return new ApiError('http', info?.message ?? `HTTP isteği başarısız (${response.status}).`, response.status, info);
  }

  async function jsonRequest<T>(path: string, guard: Guard<T>, expectedStatus: number, signal?: AbortSignal, body?: string, method = body === undefined ? 'GET' : 'POST') {
    const response = await request(path, {
      method,
      headers: headers('application/json', body !== undefined),
      signal,
      body,
    });
    if (!response.ok) throw await httpError(response, signal);
    if (response.status !== expectedStatus) {
      void response.body?.cancel().catch(() => undefined);
      throw new ApiError('protocol', 'Beklenmeyen HTTP başarı kodu.', response.status);
    }
    let value: unknown;
    try {
      value = await response.json();
    } catch (error) {
      if (error instanceof SyntaxError) throw new ApiError('protocol', 'Yanıt geçerli JSON değil.', response.status);
      throw normalizeError(error, signal);
    }
    if (!guard(value)) throw new ApiError('protocol', 'Yanıt API sözleşmesine uymuyor.', response.status);
    return { response, value };
  }

  async function subscribe(jobId: string, onEvent: (event: ProgressEvent) => void, subscription: SubscribeOptions = {}): Promise<void> {
    const controller = new AbortController();
    const signal = controller.signal;
    let reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
    const cancelReader = () => {
      const activeReader = reader;
      reader = null;
      if (activeReader) void activeReader.cancel().catch(() => undefined);
    };
    const abort = () => { controller.abort(); cancelReader(); };
    subscription.signal?.addEventListener('abort', abort, { once: true });
    if (subscription.signal?.aborted) abort();
    let lastId: string | null = null;
    let retryMs = options.reconnectDelayMs ?? 1000;
    let reconnects = 0;
    const maxReconnects = typeof subscription.maxReconnects === 'number'
      && Number.isFinite(subscription.maxReconnects) && subscription.maxReconnects >= 0
      ? subscription.maxReconnects : 5;

    try {
      while (!signal.aborted) {
        let retryAfter: number | null = null;
        let callbackFailed = false;
        let callbackError: unknown;
        const runCallback = (callback: () => void) => {
          try {
            callback();
          } catch (error) {
            callbackFailed = true;
            callbackError = error;
            throw error;
          }
        };
        try {
          const requestHeaders = headers('text/event-stream');
          if (lastId !== null && lastId !== '') requestHeaders.set('Last-Event-ID', lastId);
          const response = await request(`${jobPath(jobId)}/events`, { headers: requestHeaders, signal });
          if (response.status === 204) return;
          if (!response.ok) {
            const seconds = response.headers.get('Retry-After');
            if (response.status === 503 && seconds !== null && /^[0-9]+$/.test(seconds)) {
              retryAfter = Math.min(Number(seconds) * 1000, MAX_RETRY_MS);
            }
            throw await httpError(response, signal);
          }
          if (response.status !== 200 || response.headers.get('Content-Type')?.split(';')[0]?.trim().toLowerCase() !== 'text/event-stream' || !response.body) {
            void response.body?.cancel().catch(() => undefined);
            throw new ApiError('protocol', 'Yanıt okunabilir bir SSE akışı değil.', response.status);
          }
          let terminal = false;
          let eventsInStream = 0;
          const parser = createSseParser((message) => {
            if (terminal || signal.aborted) return;
            if (message.id !== null) lastId = message.id;
            let value: unknown;
            try {
              value = JSON.parse(message.data);
            } catch {
              runCallback(() => subscription.onError?.(new ApiError('protocol', 'SSE olayı geçerli JSON değil.')));
              return;
            }
            if (!isProgressEvent(value)) {
              runCallback(() => subscription.onError?.(new ApiError('protocol', 'SSE olayı ilerleme sözleşmesine uymuyor.')));
              return;
            }
            terminal = value.state === 'succeeded' || value.state === 'failed' || value.state === 'cancelled';
            eventsInStream += 1;
            // İlk olay anlık durumdur; yeniden bağlanma sayacını sıfırlamaz.
            if (eventsInStream > 1) reconnects = 0;
            runCallback(() => onEvent(value));
          });
          const currentReader = response.body.getReader();
          reader = currentReader;
          const decoder = new TextDecoder();
          try {
            while (!signal.aborted && !terminal) {
              const chunk = await currentReader.read();
              if (chunk.done) {
                parser.push(decoder.decode());
                parser.end();
                break;
              }
              parser.push(decoder.decode(chunk.value, { stream: true }));
            }
          } finally {
            retryMs = Math.min(Math.max(0, parser.retryMs ?? retryMs), MAX_RETRY_MS);
            cancelReader();
            currentReader.releaseLock();
          }
          if (signal.aborted || terminal) return;
          throw new ApiError('network', 'İlerleme akışı terminal olaydan önce kapandı.');
        } catch (error) {
          if (callbackFailed) throw callbackError;
          if (signal.aborted) return;
          const failure = normalizeError(error, signal);
          subscription.onError?.(failure);
          if (signal.aborted) return;
          if (failure.kind === 'protocol' || failure.kind === 'aborted'
            || (failure.kind === 'http' && failure.status !== null && failure.status >= 400 && failure.status < 500)
            || reconnects >= maxReconnects) throw failure;
          reconnects += 1;
          await waitForReconnect(retryAfter ?? retryMs, signal);
        }
      }
    } finally {
      subscription.signal?.removeEventListener('abort', abort);
      cancelReader();
      controller.abort();
    }
  }

  return {
    async health(signal) {
      return (await jsonRequest('/v1/health', isHealthResponse, 200, signal)).value;
    },
    async createJob(requestBody, signal) {
      const { response, value } = await jsonRequest('/v1/jobs', isJobStatusResponse, 202, signal, JSON.stringify(requestBody));
      return { jobId: value.job_id, location: response.headers.get('Location'), status: value };
    },
    async getJob(jobId, signal) {
      return (await jsonRequest(jobPath(jobId), isJobStatusResponse, 200, signal)).value;
    },
    async cancelJob(jobId, signal) {
      return (await jsonRequest(`${jobPath(jobId)}/cancel`, isJobStatusResponse, 200, signal, undefined, 'POST')).value;
    },
    async getGlb(jobId, signal) {
      const response = await request(`${jobPath(jobId)}/glb`, { headers: headers('model/gltf-binary'), signal });
      if (!response.ok) throw await httpError(response, signal);
      if (response.status !== 200 || response.headers.get('Content-Type')?.split(';')[0]?.trim().toLowerCase() !== 'model/gltf-binary') {
        void response.body?.cancel().catch(() => undefined);
        throw new ApiError('protocol', 'Yanıt GLB sözleşmesine uymuyor.', response.status);
      }
      try {
        return await response.arrayBuffer();
      } catch (error) {
        throw normalizeError(error, signal);
      }
    },
    subscribe,
  };
}
