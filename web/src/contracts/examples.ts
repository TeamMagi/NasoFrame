import jobRequest from '../../../docs/contracts/job_request/example.json';
import jobStatus from '../../../docs/contracts/job_status/example.json';
import geometryResult from '../../../docs/contracts/geometry_result/example.json';
import editDocument from '../../../docs/contracts/edit_document/example.json';
import progressEvent from '../../../docs/contracts/progress_event/example.json';
import captureValidation from '../../../docs/contracts/capture_validation/example.json';
import type {
  CaptureValidation, EditDocument, ErrorCode, ErrorInfo, GeometryResult, JobRequest,
  JobState, JobStatusResponse, MediaInput, NoseMeasurements, ProgressEvent,
  QualityMode, StageKind, ToolEdit, UploadInfo, ValidationIssue, ViewLabel,
} from './index';
import type { FrameSource } from '@contracts/FrameSource';
import type { Intrinsics } from '@contracts/Intrinsics';
import type { IntrinsicsSource } from '@contracts/IntrinsicsSource';
import type { IssueCode } from '@contracts/IssueCode';
import type { MediaKind } from '@contracts/MediaKind';
import type { PhotoInfo } from '@contracts/PhotoInfo';
import type { ScaleInfo } from '@contracts/ScaleInfo';
import type { ScaleSource } from '@contracts/ScaleSource';
import type { Severity } from '@contracts/Severity';
import type { SkippedView } from '@contracts/SkippedView';
import type { ViewUse } from '@contracts/ViewUse';

export type Guard<T> = (value: unknown) => value is T;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

// Alan haritası tüm zorunlu alanları kapsar; bindings değişirse derleme uyarır.
export function objectOf<T extends object>(fields: { [K in keyof T]-?: Guard<T[K]> }): Guard<T> {
  return (value: unknown): value is T => isRecord(value)
    && Object.entries<Guard<unknown>>(fields).every(([key, guard]) => guard(value[key]));
}

export const isString: Guard<string> = (value): value is string => typeof value === 'string';
export const isNumber: Guard<number> = (value): value is number => typeof value === 'number' && Number.isFinite(value);
export const isBoolean: Guard<boolean> = (value): value is boolean => typeof value === 'boolean';
export const isVersion: Guard<number> = (value): value is number => value === 1;
export const isIndex: Guard<number> = (value): value is number => isNumber(value) && Number.isInteger(value) && value >= 0;
export const isProgress: Guard<number> = (value): value is number => isNumber(value) && value >= 0 && value <= 1;

export function nullable<T>(guard: Guard<T>): Guard<T | null> {
  return (value): value is T | null => value === null || guard(value);
}

export function arrayOf<T>(guard: Guard<T>): Guard<T[]> {
  return (value): value is T[] => Array.isArray(value) && value.every((item: unknown) => guard(item));
}

// Eksik veya kaldırılmış enum üyeleri derlemede yakalanır.
export function oneOf<T extends string>() {
  return <const Values extends readonly T[]>(values: Values & (Exclude<T, Values[number]> extends never ? unknown : never)): Guard<T> =>
    (value): value is T => typeof value === 'string' && values.some((allowed) => allowed === value);
}

const isQuality = oneOf<QualityMode>()(['fast', 'high'] as const satisfies readonly QualityMode[]);
export const isState = oneOf<JobState>()(['queued', 'running', 'succeeded', 'failed', 'cancelled'] as const satisfies readonly JobState[]);
export const isStage = oneOf<StageKind>()(['ingest', 'perceive', 'fit', 'refine', 'texture', 'package'] as const satisfies readonly StageKind[]);
export const isView = oneOf<ViewLabel>()(['front', 'left_oblique', 'right_oblique', 'left_profile', 'right_profile', 'basal'] as const satisfies readonly ViewLabel[]);
const isMediaKind = oneOf<MediaKind>()(['photo', 'video'] as const satisfies readonly MediaKind[]);
export const isErrorCode = oneOf<ErrorCode>()(['invalid_input', 'no_face', 'missing_view', 'model_unavailable', 'gpu_unavailable', 'timeout', 'cancelled', 'not_found', 'conflict', 'unauthorized', 'forbidden', 'second_factor_required', 'internal'] as const satisfies readonly ErrorCode[]);
const isScaleSource = oneOf<ScaleSource>()(['known_ipd', 'iris', 'ipd_prior', 'combined'] as const satisfies readonly ScaleSource[]);
const isFrameSource = oneOf<FrameSource>()(['photo', 'video_frame'] as const satisfies readonly FrameSource[]);
const isIntrinsicsSource = oneOf<IntrinsicsSource>()(['exif', 'assumed'] as const satisfies readonly IntrinsicsSource[]);
const isSeverity = oneOf<Severity>()(['blocking', 'warning'] as const satisfies readonly Severity[]);
const isIssueCode = oneOf<IssueCode>()(['blurry', 'too_dark', 'too_bright', 'face_too_small', 'no_face', 'multiple_faces', 'wrong_slot', 'missing_required_view', 'glasses', 'hair_occlusion'] as const satisfies readonly IssueCode[]);

export const isMediaInput = objectOf<MediaInput>({ file_id: isString, kind: isMediaKind, view: nullable(isView) });
const hasUploadFields = objectOf<UploadInfo>({
  id: isString, file_id: isString, kind: isMediaKind, view: nullable(isView),
  size: isIndex, capture_id: isString, device_name: nullable(isString),
  completed_at: isIndex, bound: isBoolean,
});
export function isUploadInfo(value: unknown): value is UploadInfo {
  // OpenAPI ek alanları yasaklar; bütün zorunlu alanlar yukarıda denetlenir.
  return hasUploadFields(value) && Object.keys(value).length === 9;
}
export const isErrorInfo = objectOf<ErrorInfo>({
  code: isErrorCode, message: isString, stage: nullable(isStage),
  file_id: nullable(isString), view: nullable(isView), retryable: isBoolean,
});
export const isScaleInfo = objectOf<ScaleInfo>({ factor: isNumber, sigma_rel: isNumber, source: isScaleSource, estimated: isBoolean });
export const isMeasurements = objectOf<NoseMeasurements>({
  nose_length_mm: nullable(isNumber), tip_projection_mm: nullable(isNumber),
  alar_width_mm: nullable(isNumber), nasofrontal_angle_deg: nullable(isNumber),
  nasolabial_angle_deg: nullable(isNumber), dorsal_deviation_mm: nullable(isNumber),
});
const isViewUse = objectOf<ViewUse>({ file_id: isString, view: nullable(isView) });
const isSkippedView = objectOf<SkippedView>({ file_id: isString, view: nullable(isView), reason: isString });
const isToolEdit = objectOf<ToolEdit>({ tool: isString, value: isNumber });
const isIntrinsics = objectOf<Intrinsics>({ fx: isNumber, fy: isNumber, cx: isNumber, cy: isNumber });
const isPhotoInfo = objectOf<PhotoInfo>({
  file_id: isString, source: isFrameSource, width: isNumber, height: isNumber,
  exif_orientation: isNumber, intrinsics: nullable(isIntrinsics),
  intrinsics_source: nullable(isIntrinsicsSource), requested_view: nullable(isView),
  detected_view: nullable(isView), yaw_deg: nullable(isNumber), pitch_deg: nullable(isNumber), roll_deg: nullable(isNumber),
});
const isValidationIssue = objectOf<ValidationIssue>({
  code: isIssueCode, severity: isSeverity, message: isString,
  view: nullable(isView), file_id: nullable(isString),
});

export const isJobRequest = objectOf<JobRequest>({ schema_version: isVersion, quality: isQuality, media: arrayOf(isMediaInput) });
export const isGeometryResult = objectOf<GeometryResult>({
  schema_version: isVersion, job_id: isString, template_hash: isString,
  glb_file_id: isString, rig_file_id: isString, rig_vertex_count: isIndex,
  glb_to_rig_vertex: arrayOf(isIndex), scale: isScaleInfo, measurements: isMeasurements,
  used_views: arrayOf(isViewUse), skipped_views: arrayOf(isSkippedView),
});
export const isJobStatusResponse = objectOf<JobStatusResponse>({
  schema_version: isVersion, job_id: isString, state: isState, stage: nullable(isStage),
  stage_progress: nullable(isProgress), error: nullable(isErrorInfo), result: nullable(isGeometryResult),
});
export const isProgressEvent = objectOf<ProgressEvent>({
  schema_version: isVersion, job_id: isString, state: isState, stage: nullable(isStage),
  stage_progress: nullable(isProgress), message: nullable(isString), error: nullable(isErrorInfo), at_unix_ms: isNumber,
});
export const isEditDocument = objectOf<EditDocument>({
  schema_version: isVersion, job_id: isString, template_hash: isString, rig_hash: isString, edits: arrayOf(isToolEdit),
});
export const isCaptureValidation = objectOf<CaptureValidation>({ schema_version: isVersion, photos: arrayOf(isPhotoInfo), issues: arrayOf(isValidationIssue) });

export const exampleJson = { jobRequest, jobStatus, geometryResult, editDocument, progressEvent, captureValidation };

function requireValid<T>(value: unknown, guard: Guard<T>, name: string): T {
  if (!guard(value)) throw new Error(`Sözleşme örneği geçersiz: ${name}`);
  return value;
}

export function validateExamples() {
  return {
    jobRequest: requireValid(jobRequest, isJobRequest, 'job_request'),
    jobStatus: requireValid(jobStatus, isJobStatusResponse, 'job_status'),
    geometryResult: requireValid(geometryResult, isGeometryResult, 'geometry_result'),
    editDocument: requireValid(editDocument, isEditDocument, 'edit_document'),
    progressEvent: requireValid(progressEvent, isProgressEvent, 'progress_event'),
    captureValidation: requireValid(captureValidation, isCaptureValidation, 'capture_validation'),
  };
}
