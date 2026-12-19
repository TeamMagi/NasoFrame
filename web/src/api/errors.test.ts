import { describe, expect, it } from 'vitest';
import openapi from '../../../docs/api/openapi.json';
import type { ErrorInfo } from '../contracts';
import { isErrorCode } from '../contracts/examples';
import { describeApiError } from './errors';
import { ApiError } from './types';

const info: ErrorInfo = {
  code: 'invalid_input', message: 'Geçersiz istek.', stage: null, file_id: null, view: null, retryable: false,
};
const authenticationDetails: (ErrorInfo | null)[] = [null, info, { ...info, code: 'second_factor_required' }];

describe('API hata açıklamaları', () => {
  it.each(authenticationDetails)
    ('401 durumunda hata kodundan bağımsız giriş anahtarını seçer: %j', (details) => {
      expect(describeApiError(new ApiError('http', 'Dahili açıklama SAD-12', 401, details)))
        .toEqual({ key: 'errors.http_401', retryable: false });
    });

  it.each(['Lisans geçerli değil.', 'LİSANS geçerli değil.', 'License expired.', 'LICENCE rejected.'])
    ('403 lisans iletisini ayırt eder: %s', (message) => {
      expect(describeApiError(new ApiError('http', 'Hata', 403, { ...info, message })))
        .toEqual({ key: 'errors.http_403_license', retryable: false });
    });

  it.each([null, { ...info, message: 'Yetkiniz yok.' }, { ...info, message: '' }])
    ('lisansla ilgisiz 403 için genel yetki anahtarını seçer: %j', (details) => {
      expect(describeApiError(new ApiError('http', 'Lisans', 403, details)))
        .toEqual({ key: 'errors.forbidden', retryable: false });
    });

  it.each(openapi.components.schemas.ErrorCode.enum)('ErrorInfo kodunu anahtara çevirir: %s', (code) => {
    if (!isErrorCode(code)) throw new Error('OpenAPI hata kodu korumada eksik.');
    expect(describeApiError(new ApiError('http', 'Hata', 400, { ...info, code, retryable: true })))
      .toEqual({ key: `errors.${code}`, retryable: true });
  });

  it('ağ ve protokol hatalarını eşler', () => {
    expect(describeApiError(new ApiError('network'))).toEqual({ key: 'errors.network', retryable: true });
    expect(describeApiError(new ApiError('protocol'))).toEqual({ key: 'errors.protocol', retryable: false });
  });

  it.each([undefined, null, 'hata', {}, new Error('Lisans'), new TypeError('Failed to fetch'),
    new ApiError('aborted'), new ApiError('http', 'Hata', 500)])
    ('diğer hataları genel anahtara çevirir: %j', (error) => {
      expect(describeApiError(error)).toEqual({ key: 'errors.unknown', retryable: false });
    });

  it('yeniden denenebilirliği bütün dallarda ApiError üzerinden korur', () => {
    for (const [kind, status, message] of [
      ['http', 401, 'Giriş gerekli.'], ['http', 403, 'Lisans yok.'], ['http', 403, 'Yetkiniz yok.'],
      ['http', 503, 'Hata'], ['network', null, 'Hata'], ['protocol', null, 'Hata'], ['aborted', null, 'Hata'],
    ] as const) {
      const error = new ApiError(kind, message, status, { ...info, message, retryable: true });
      expect(describeApiError(error).retryable).toBe(error.retryable);
    }
  });
});
