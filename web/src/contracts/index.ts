export type { JobRequest } from '@contracts/JobRequest';
export type { JobStatusResponse } from '@contracts/JobStatusResponse';
export type { JobState } from '@contracts/JobState';
export type { ProgressEvent } from '@contracts/ProgressEvent';
export type { GeometryResult } from '@contracts/GeometryResult';
export type { NoseMeasurements } from '@contracts/NoseMeasurements';
export type { EditDocument } from '@contracts/EditDocument';
export type { ToolEdit } from '@contracts/ToolEdit';
export type { ErrorInfo } from '@contracts/ErrorInfo';
export type { ErrorCode } from '@contracts/ErrorCode';
export type { CaptureValidation } from '@contracts/CaptureValidation';
export type { ValidationIssue } from '@contracts/ValidationIssue';
export type { Rig } from '@contracts/Rig';
export type { SurfacePoint } from '@contracts/SurfacePoint';
export type { PivotDef } from '@contracts/PivotDef';
export type { AxisDef } from '@contracts/AxisDef';
export type { ToolDef } from '@contracts/ToolDef';
export type { Unit } from '@contracts/Unit';
export type { StageKind } from '@contracts/StageKind';
export type { QualityMode } from '@contracts/QualityMode';
export type { MediaInput } from '@contracts/MediaInput';
export type { ViewLabel } from '@contracts/ViewLabel';
// Facemodel Measurements dışa aktarılmaz: NaN/null uyumsuzluğu vardır.
// JSON sözleşmesinde eksik ölçümleri null ile taşıyan NoseMeasurements kullanılır.
export type { Patient } from '@contracts/Patient';
export type { PatientExport } from '@contracts/PatientExport';
export type { Consent } from '@contracts/Consent';
export type { Session } from '@contracts/Session';
export type { AuditAction } from '@contracts/AuditAction';
export type { AuditObject } from '@contracts/AuditObject';
export type { AuditOutcome } from '@contracts/AuditOutcome';
export type { AuditEntry } from '@contracts/AuditEntry';

// Bindings içinde bulunmayan OpenAPI UploadInfo şeması.
export interface UploadInfo {
  id: string;
  file_id: string;
  kind: import('@contracts/MediaKind').MediaKind;
  view: import('@contracts/ViewLabel').ViewLabel | null;
  size: number;
  capture_id: string;
  device_name: string | null;
  completed_at: number;
  bound: boolean;
}
