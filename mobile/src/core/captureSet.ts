import { clinicalViews, tr } from '../i18n/tr';
import type { Transport } from './transport';
import { isHex } from './validation';

export type View = typeof clinicalViews[number]['id'];
export type MediaKind = 'photo' | 'video';
export interface CaptureSet {
  capture_id: string;
  photos: Record<View, string | null>;
  video: { path: string; duration: number } | null;
}

export function isView(value: unknown): value is View {
  return clinicalViews.some(view => view.id === value);
}

export async function createCaptureSet(transport: Pick<Transport, 'randomHex'>): Promise<CaptureSet> {
  const capture_id = await transport.randomHex(16);
  if (!isHex(capture_id, 32)) { throw new Error(tr.errors.capture); }
  return {
    capture_id,
    photos: { front: null, left_oblique: null, right_oblique: null, left_profile: null, right_profile: null, basal: null },
    video: null,
  };
}

export function setPhoto(set: CaptureSet, view: View, path: string | null): CaptureSet {
  if (!isView(view) || (path !== null && !path.trim())) { throw new Error(tr.errors.capture); }
  return { ...set, photos: { ...set.photos, [view]: path } };
}

export function setVideo(set: CaptureSet, path: string | null, duration = 0): CaptureSet {
  if (path !== null && (!path.trim() || !Number.isFinite(duration) || duration < 5 || duration > 10)) {
    throw new Error(tr.errors.capture);
  }
  return { ...set, video: path === null ? null : { path, duration } };
}

export function captureCompletion(set: CaptureSet): { complete: boolean; missingRequired: View[]; recommended: View[] } {
  const missingRequired = clinicalViews.filter(view => view.required && !set.photos[view.id]).map(view => view.id);
  const recommended = clinicalViews.filter(view => !view.required && !set.photos[view.id]).map(view => view.id);
  return { complete: missingRequired.length === 0, missingRequired, recommended };
}
