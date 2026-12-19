export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function isInteger(value: unknown, min = 0, max = Number.MAX_SAFE_INTEGER): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= min && value <= max;
}

export function isHex(value: unknown, length: number): value is string {
  return typeof value === 'string' && value.length === length && /^[0-9a-f]+$/.test(value);
}

export function isLabel(value: unknown, max = 64): value is string {
  return typeof value === 'string' && value.trim().length > 0 &&
    Array.from(value).length <= max && !/[\u0000-\u001f\u007f-\u009f]/.test(value);
}
