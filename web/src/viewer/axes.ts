// Dünya eksenleri: docs/adr/0002-kamera-ve-eksen-kurali.md.
// Yüz +Z'ye bakar; +Z'deki Three.js kamerası orijine, yani −Z'ye bakar.
export const AXES = {
  up: '+Y',
  forward: '+Z',
  left: '+X',
  unit: 'm',
  upVector: [0, 1, 0],
  forwardVector: [0, 0, 1],
  cameraDistance: 0.6,
} as const;
