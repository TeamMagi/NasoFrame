import { describe, expect, it } from 'vitest';
import openapi from '../../../docs/api/openapi.json';
import type { UploadInfo } from './index';
import {
  exampleJson, isCaptureValidation, isEditDocument, isGeometryResult,
  isJobRequest, isJobStatusResponse, isProgressEvent, isUploadInfo, validateExamples,
} from './examples';

const cases = [
  ['job_request', exampleJson.jobRequest, isJobRequest],
  ['job_status', exampleJson.jobStatus, isJobStatusResponse],
  ['geometry_result', exampleJson.geometryResult, isGeometryResult],
  ['edit_document', exampleJson.editDocument, isEditDocument],
  ['progress_event', exampleJson.progressEvent, isProgressEvent],
  ['capture_validation', exampleJson.captureValidation, isCaptureValidation],
] as const;

const upload: UploadInfo = {
  id: 'upload-1', file_id: 'sentetik-fotoğraf', kind: 'photo', view: 'front', size: 1024,
  capture_id: 'capture-1', device_name: 'Klinik telefonu (örnek)', completed_at: 1700000000, bound: false,
};

describe('UploadInfo koruması', () => {
  it('OpenAPI alanlarıyla aynı zorunlu alanları taşır ve eksik alanları reddeder', () => {
    expect(Object.keys(upload).sort()).toEqual([...openapi.components.schemas.UploadInfo.required].sort());
    expect(isUploadInfo(upload)).toBe(true);
    for (const key of Object.keys(upload)) {
      const damaged: Record<string, unknown> = { ...upload };
      delete damaged[key];
      expect(isUploadInfo(damaged)).toBe(false);
    }
  });

  it('null olabilen alanları, tüm görünümleri ve iki medya türünü kabul eder', () => {
    expect(isUploadInfo({ ...upload, kind: 'video', view: null, device_name: null, size: 0, completed_at: 0, bound: true })).toBe(true);
    for (const view of openapi.components.schemas.ViewLabel.enum) expect(isUploadInfo({ ...upload, view })).toBe(true);
  });

  it('nesne olmayan girdileri, ek alanları ve yanlış alan değerlerini reddeder', () => {
    for (const value of [null, undefined, [], true, 'örnek', 1, { ...upload, extra: true }]) {
      expect(isUploadInfo(value)).toBe(false);
    }
    for (const [key, values] of Object.entries({
      id: [null, 1], file_id: [null, 1], kind: ['audio', null], view: ['back', 1],
      size: [-1, 0.5, NaN, Infinity, '1024'], capture_id: [null, 1], device_name: [1, false],
      completed_at: [-1, 0.5, NaN, Infinity, '1700000000'], bound: [null, 'false', 0],
    })) {
      for (const value of values) expect(isUploadInfo({ ...upload, [key]: value })).toBe(false);
    }
  });
});

describe('Sözleşme örnekleri', () => {
  it.each(cases)('%s geçerlidir; yanlış sürüm ve zorunlu alan kaybı reddedilir', (_name, example, guard) => {
    expect(guard(example)).toBe(true);
    expect(guard({ ...example, schema_version: 2 })).toBe(false);
    for (const key of Object.keys(example)) {
      const damaged: Record<string, unknown> = { ...example };
      delete damaged[key];
      expect(guard(damaged)).toBe(false);
    }
  });

  it.each(cases)('%s için nesne olmayan girdiler reddedilir', (_name, _example, guard) => {
    for (const value of [null, undefined, [], true, 'örnek', 1]) expect(guard(value)).toBe(false);
  });

  it('doğrulanmış örnekleri tip dönüşümü olmadan döndürür', () => {
    expect(validateExamples()).toEqual(exampleJson);
  });

  it('geçersiz enumları iç içe alanlarda da reddeder', () => {
    expect(isJobRequest({ ...exampleJson.jobRequest, quality: 'ultra' })).toBe(false);
    expect(isJobRequest({ ...exampleJson.jobRequest, media: [{ file_id: 'sentetik', kind: 'audio', view: null }] })).toBe(false);
    expect(isJobRequest({ ...exampleJson.jobRequest, media: [{ file_id: 'sentetik', kind: 'photo', view: 'back' }] })).toBe(false);
    expect(isJobStatusResponse({ ...exampleJson.jobStatus, state: 'done' })).toBe(false);
    expect(isJobStatusResponse({ ...exampleJson.jobStatus, stage: 'unknown' })).toBe(false);
    expect(isProgressEvent({ ...exampleJson.progressEvent, state: 'done' })).toBe(false);
    expect(isProgressEvent({ ...exampleJson.progressEvent, stage: 'unknown' })).toBe(false);
    expect(isProgressEvent({ ...exampleJson.progressEvent, error: { code: 'unknown', message: '', stage: null, view: null, file_id: null, retryable: false } })).toBe(false);
    expect(isGeometryResult({ ...exampleJson.geometryResult, scale: { ...exampleJson.geometryResult.scale, source: 'guess' } })).toBe(false);
    expect(isCaptureValidation({ ...exampleJson.captureValidation, issues: [{ ...exampleJson.captureValidation.issues[0], severity: 'info' }] })).toBe(false);
    expect(isCaptureValidation({ ...exampleJson.captureValidation, photos: [{ ...exampleJson.captureValidation.photos[0], source: 'webcam' }] })).toBe(false);
  });

  it('yanlış alan türlerini ve sonlu olmayan sayıları reddeder', () => {
    expect(isEditDocument({ ...exampleJson.editDocument, edits: [{ tool: 'tip_projection', value: '1' }] })).toBe(false);
    expect(isEditDocument({ ...exampleJson.editDocument, edits: [{ tool: 'tip_projection', value: NaN }] })).toBe(false);
    expect(isGeometryResult({ ...exampleJson.geometryResult, measurements: { ...exampleJson.geometryResult.measurements, nose_length_mm: Infinity } })).toBe(false);
    expect(isProgressEvent({ ...exampleJson.progressEvent, stage_progress: 2 })).toBe(false);
    expect(isGeometryResult({ ...exampleJson.geometryResult, glb_to_rig_vertex: [0, '1'] })).toBe(false);
  });
});
