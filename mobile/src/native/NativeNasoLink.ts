import type {TurboModule} from 'react-native';
import {TurboModuleRegistry} from 'react-native';

export type NativeHeaders = {[name: string]: string};
export type NativeResponse = {
  status: number;
  headers: NativeHeaders;
  body: string;
};

export interface Spec extends TurboModule {
  request(
    method: string,
    url: string,
    headers: NativeHeaders,
    body: string | null,
    spki: string,
    timeoutMs: number,
  ): Promise<NativeResponse>;
  uploadRange(
    url: string,
    headers: NativeHeaders,
    path: string,
    offset: number,
    length: number,
    spki: string,
    timeoutMs: number,
  ): Promise<NativeResponse>;
  sha256File(path: string): Promise<string>;
  fileSize(path: string): Promise<number>;
  deleteFile(path: string): Promise<boolean>;
  decodeQr(path: string): Promise<string | null>;
  readAppFile(name: string): Promise<string | null>;
  writeAppFile(name: string, text: string): Promise<void>;
  randomHex(bytes: number): Promise<string>;
}

export default TurboModuleRegistry.getEnforcing<Spec>('NasoLink');
