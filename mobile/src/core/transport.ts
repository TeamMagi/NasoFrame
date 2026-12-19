export type NativeHeaders = { [name: string]: string };
export type NativeResponse = { status: number; headers: NativeHeaders; body: string };

export interface Transport {
  request(method: string, url: string, headers: NativeHeaders, body: string | null, spki: string, timeoutMs: number): Promise<NativeResponse>;
  uploadRange(url: string, headers: NativeHeaders, path: string, offset: number, length: number, spki: string, timeoutMs: number): Promise<NativeResponse>;
  sha256File(path: string): Promise<string>;
  fileSize(path: string): Promise<number>;
  deleteFile(path: string): Promise<boolean>;
  readAppFile(name: string): Promise<string | null>;
  writeAppFile(name: string, text: string): Promise<void>;
  randomHex(bytes: number): Promise<string>;
}

export function nativeTransport(): Transport {
  // Saf çekirdek içe aktarılırken React Native çalışma zamanı yüklenmez.
  const native = () => import('../native/NativeNasoLink').then(module => module.default);
  return {
    request: async (...args) => (await native()).request(...args),
    uploadRange: async (...args) => (await native()).uploadRange(...args),
    sha256File: async path => (await native()).sha256File(path),
    fileSize: async path => (await native()).fileSize(path),
    deleteFile: async path => (await native()).deleteFile(path),
    readAppFile: async name => (await native()).readAppFile(name),
    writeAppFile: async (name, value) => (await native()).writeAppFile(name, value),
    randomHex: async bytes => (await native()).randomHex(bytes),
  };
}
