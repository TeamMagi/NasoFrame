import type { Rig, ToolDef, SurfacePoint, PivotDef, AxisDef, Unit } from './index';
import { objectOf, oneOf, arrayOf, isRecord, isString, isNumber, isIndex, isVersion, type Guard } from './examples';

const isTriple: Guard<[number, number, number]> = (value): value is [number, number, number] =>
  Array.isArray(value) && value.length === 3 && value.every(isNumber);
const onlyKeys = (value: Record<string, unknown>, keys: string[]) =>
  Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key));

export const isUnit = oneOf<Unit>()(['mm', 'deg']);
const isLandmarkPivot = objectOf<{ landmark: string }>({ landmark: isString });
export const isPivotDef: Guard<PivotDef> = (value): value is PivotDef => value === 'centroid'
  || (isRecord(value) && onlyKeys(value, ['landmark']) && isLandmarkPivot(value));
const isBetween = objectOf<{ from: string; to: string }>({ from: isString, to: isString });
export const isAxisDef: Guard<AxisDef> = (value): value is AxisDef => {
  if (value === 'normal' || value === 'lateral_x') return true;
  if (!isRecord(value)) return false;
  return (onlyKeys(value, ['fixed']) && isTriple(value.fixed) && Math.hypot(...value.fixed) > 0)
    || (onlyKeys(value, ['between']) && isRecord(value.between)
      && onlyKeys(value.between, ['from', 'to']) && isBetween(value.between));
};
const isPointShape = objectOf<SurfacePoint>({ face: isIndex, bary: isTriple, vertices: isTriple });
export const isSurfacePoint: Guard<SurfacePoint> = (value): value is SurfacePoint => isPointShape(value)
  && value.vertices.every(isIndex) && new Set(value.vertices).size === 3
  && value.bary.every((weight) => weight >= 0)
  && Math.abs(value.bary.reduce((sum, weight) => sum + weight, 0) - 1) <= 1e-12;
const isToolShape = objectOf<ToolDef>({
  name: isString, unit: isUnit, min: isNumber, max: isNumber,
  vertices: arrayOf(isIndex), weights: arrayOf(isNumber), pivot: isPivotDef, axis: isAxisDef,
});
export const isToolDef: Guard<ToolDef> = (value): value is ToolDef => isToolShape(value)
  && value.min < 0 && value.max > 0 && value.vertices.length > 0
  && value.vertices.length === value.weights.length
  && value.vertices.every((vertex, i) => i === 0 || vertex > value.vertices[i - 1]!)
  && value.weights.every((weight) => weight > 0 && weight <= 1);
const isLandmarks: Guard<Rig['landmarks']> = (value): value is Rig['landmarks'] =>
  isRecord(value) && Object.values(value).every(isSurfacePoint);
export const isRig = objectOf<Rig>({
  schema_version: isVersion, template_hash: (value): value is string => isString(value) && /^[0-9a-f]{16}$/.test(value),
  landmarks: isLandmarks, tools: arrayOf(isToolDef),
});
