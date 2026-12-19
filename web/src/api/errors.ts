import { ApiError } from './types';

export function describeApiError(error: unknown): { key: string; retryable: boolean } {
  if (!(error instanceof ApiError)) return { key: 'errors.unknown', retryable: false };

  let key: string;
  if (error.kind === 'http' && error.status === 401) key = 'errors.http_401';
  else if (error.kind === 'http' && error.status === 403) {
    key = /l[iİı]sans|licen[cs]e/i.test(error.info?.message ?? '')
      ? 'errors.http_403_license' : 'errors.forbidden';
  } else if (error.info) key = `errors.${error.info.code}`;
  else if (error.kind === 'network') key = 'errors.network';
  else if (error.kind === 'protocol') key = 'errors.protocol';
  else key = 'errors.unknown';

  return { key, retryable: error.retryable };
}
