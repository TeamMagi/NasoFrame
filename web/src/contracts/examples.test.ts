import { describe, expect, it } from 'vitest';
import {
  exampleJson, isCaptureValidation, isEditDocument, isGeometryResult,
  isJobRequest, isJobStatusResponse, isProgressEvent, validateExamples,
} from './examples';

const cases = [
  ['job_request', exampleJson.jobRequest, isJobRequest],
  ['job_status', exampleJson.jobStatus, isJobStatusResponse],
  ['geometry_result', exampleJson.geometryResult, isGeometryResult],
  ['edit_document', exampleJson.editDocument, isEditDocument],
  ['progress_event', exampleJson.progressEvent, isProgressEvent],
  ['capture_validation', exampleJson.captureValidation, isCaptureValidation],
] as const;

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
