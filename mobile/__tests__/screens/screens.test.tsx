import React from 'react';
import TestRenderer, { act, type ReactTestInstance, type ReactTestRenderer } from 'react-test-renderer';
import { Alert, AppState, Linking, Platform, Text } from 'react-native';
import * as CameraApi from 'react-native-vision-camera';
import * as Keychain from 'react-native-keychain';
import AppShell from '../../src/app/AppShell';
import { AppRuntime } from '../../src/app/runtime';
import PairingScreen from '../../src/screens/PairingScreen';
import CaptureScreen from '../../src/screens/CaptureScreen';
import { QueueScreen } from '../../src/screens/QueueScreen';
import { SettingsScreen } from '../../src/screens/SettingsScreen';
import { tr } from '../../src/i18n/tr';
import NativeNasoLink from '../../src/native/NativeNasoLink';
import { device, DEVICE_ID, fakeSecrets, fakeTransport, offer, offerText, reply, SHA256, TOKEN } from '../core/helpers';

jest.mock('../../src/native/NativeNasoLink', () => ({ __esModule: true, default: {} }));
jest.mock('react-native-keychain', () => ({
  ACCESSIBLE: { WHEN_UNLOCKED_THIS_DEVICE_ONLY: 'device' },
  getGenericPassword: jest.fn(), setGenericPassword: jest.fn(), resetGenericPassword: jest.fn(),
}));
// Jest dinamik import() desteklemez (--experimental-vm-modules yok); AppShell'in varsayılan
// bağımlılıkları bu testte aynı davranışla, duran require ile sağlanır.
jest.mock('../../src/core/pairing', () => {
  const actual = jest.requireActual('../../src/core/pairing');
  return { ...actual, keychainSecretStore: () => {
    const keychain = jest.requireMock('react-native-keychain');
    const service = 'com.nasoframe.capture.pairing.v1';
    return {
      load: async () => {
        const entry = await keychain.getGenericPassword({ service });
        return entry ? JSON.parse(entry.password) : null;
      },
      save: async (value: unknown) => { await keychain.setGenericPassword('phone', JSON.stringify(value), { service }); },
      clear: async () => { await keychain.resetGenericPassword({ service }); },
    };
  } };
});
jest.mock('../../src/core/transport', () => {
  const actual = jest.requireActual('../../src/core/transport');
  return { ...actual, nativeTransport: () => jest.requireMock('../../src/native/NativeNasoLink').default };
});
jest.mock('react-native-safe-area-context', () => {
  const React = require('react');
  const { View } = require('react-native');
  return { SafeAreaProvider: View, SafeAreaView: View, initialWindowMetrics: null, useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) };
});
jest.mock('react-native-vision-camera', () => {
  const React = require('react');
  const { View } = require('react-native');
  return {
    Camera: (props: object) => React.createElement(View, { ...props, testID: 'camera' }),
    CommonResolutions: { HIGHEST_4_3: {}, FHD_16_9: {} },
    useCameraDevice: () => ({ getSupportedResolutions: () => [{ width: 4000, height: 3000 }] }),
    useCameraPermission: jest.fn(), useObjectOutput: jest.fn((options: object) => options),
    isScannedCode: (value: object) => 'value' in value,
    usePhotoOutput: jest.fn(), useVideoOutput: () => ({}),
  };
});

const permission = jest.mocked(CameraApi.useCameraPermission);
const photoOutput = jest.mocked(CameraApi.usePhotoOutput);
const keychain = jest.mocked(Keychain);
const info = { id: offer().id, addrs: offer().addrs, port: offer().port, spki: offer().spki, device_id: DEVICE_ID, token: TOKEN };
let renderer: ReactTestRenderer;

async function render(element: React.ReactElement) { await act(async () => { renderer = TestRenderer.create(element); }); }
function button(id: string): ReactTestInstance { return renderer.root.findByProps({ testID: id }); }
function action(label: string): ReactTestInstance { return renderer.root.findAll(node => node.props.accessibilityRole === 'button' && node.findAllByType(Text).some(text => text.props.children === label))[0]; }
function contains(value: string) { return renderer.root.findAllByType(Text).some(node => JSON.stringify(node.props.children).includes(value)); }
async function press(node: ReactTestInstance) { await act(async () => { node.props.onPress(); }); }
async function scan(value: string) {
  const calls = jest.mocked(CameraApi.useObjectOutput).mock.calls;
  const options = calls[calls.length - 1][0];
  await act(async () => { options.onObjectsScanned?.([{ value } as never]); });
}

beforeEach(() => {
  jest.clearAllMocks();
  Object.defineProperty(Platform, 'OS', { configurable: true, value: 'ios' });
  Object.defineProperty(AppState, 'currentState', { configurable: true, value: 'active' });
  permission.mockReturnValue({ hasPermission: true, canRequestPermission: true, requestPermission: jest.fn() } as never);
  keychain.getGenericPassword.mockResolvedValue(false);
  keychain.resetGenericPassword.mockResolvedValue(true);
  keychain.setGenericPassword.mockResolvedValue({ service: 'test', storage: 'test' } as never);
});
afterEach(async () => { if (renderer) { await act(async () => renderer.unmount()); } jest.useRealTimers(); });

test('geçersiz QR mesajı gösterilir ve yeniden tarama açılır', async () => {
  const runtime = new AppRuntime(fakeTransport(), fakeSecrets());
  await render(<PairingScreen runtime={runtime} />);
  await scan('geçersiz');
  expect(contains(tr.offer.invalid)).toBe(true);
  await press(action(tr.ui.scanAgain));
  expect(contains(tr.ui.scan)).toBe(true);
});

test.each([true, false])('Android QR çözümü ve doğrulaması: %s', async valid => {
  jest.useFakeTimers();
  Object.defineProperty(Platform, 'OS', { configurable: true, value: 'android' });
  const capturePhotoToFile = jest.fn().mockResolvedValue({ filePath: '/private/qr.jpg' });
  photoOutput.mockReturnValue({ capturePhotoToFile } as never);
  NativeNasoLink.decodeQr = jest.fn().mockResolvedValue(valid ? offerText(offer()) : 'geçersiz');
  const runtime = new AppRuntime(fakeTransport(), fakeSecrets());
  await render(<PairingScreen runtime={runtime} />);
  await act(async () => { button('camera').props.onStarted(); });
  await act(async () => { await jest.advanceTimersByTimeAsync(800); });
  expect(capturePhotoToFile).toHaveBeenCalledWith({ flashMode: 'off', enableShutterSound: false }, {});
  expect(NativeNasoLink.decodeQr).toHaveBeenCalledWith('/private/qr.jpg');
  expect(contains(valid ? tr.ui.scanned : tr.offer.invalid)).toBe(true);
  await act(async () => { await jest.advanceTimersByTimeAsync(2400); });
  expect(capturePhotoToFile).toHaveBeenCalledTimes(1);
});

test('Android tarayıcı ekran kapanınca döngüyü durdurur', async () => {
  jest.useFakeTimers();
  Object.defineProperty(Platform, 'OS', { configurable: true, value: 'android' });
  const capturePhotoToFile = jest.fn().mockResolvedValue({ filePath: '/private/qr.jpg' });
  photoOutput.mockReturnValue({ capturePhotoToFile } as never);
  NativeNasoLink.decodeQr = jest.fn().mockResolvedValue(null);
  await render(<PairingScreen runtime={new AppRuntime(fakeTransport(), fakeSecrets())} />);
  await act(async () => { button('camera').props.onStarted(); await jest.advanceTimersByTimeAsync(800); });
  await act(async () => { await jest.advanceTimersByTimeAsync(800); });
  expect(capturePhotoToFile).toHaveBeenCalledTimes(1);
  await act(async () => { renderer.unmount(); });
  await act(async () => { await jest.advanceTimersByTimeAsync(2400); });
  expect(capturePhotoToFile).toHaveBeenCalledTimes(1);
});

test('Android ekranı çekim sırasında kapansa bile geçici fotoğraf çözücüye teslim edilir', async () => {
  jest.useFakeTimers();
  Object.defineProperty(Platform, 'OS', { configurable: true, value: 'android' });
  let finishCapture: (photo: { filePath: string }) => void = () => {};
  const capturePhotoToFile = jest.fn(() => new Promise<{ filePath: string }>(resolve => { finishCapture = resolve; }));
  photoOutput.mockReturnValue({ capturePhotoToFile } as never);
  NativeNasoLink.decodeQr = jest.fn().mockResolvedValue(offerText(offer()));
  await render(<PairingScreen runtime={new AppRuntime(fakeTransport(), fakeSecrets())} />);
  await act(async () => { button('camera').props.onStarted(); });
  await act(async () => { await jest.advanceTimersByTimeAsync(800); });
  await act(async () => { renderer.unmount(); });
  await act(async () => { finishCapture({ filePath: '/private/qr.jpg' }); });
  expect(NativeNasoLink.decodeQr).toHaveBeenCalledWith('/private/qr.jpg');
  await act(async () => { await jest.advanceTimersByTimeAsync(2400); });
  expect(capturePhotoToFile).toHaveBeenCalledTimes(1);
});

test.each(['active', 'rejected'] as const)('QR ile eşleştirme: %s', async result => {
  jest.useFakeTimers();
  const transport = fakeTransport();
  const secrets = fakeSecrets();
  transport.request.mockImplementation(async (method) => method === 'POST'
    ? reply({ device_id: DEVICE_ID, token: TOKEN, server_id: info.id, state: 'pending', kind: 'phone' })
    : result === 'rejected' ? reply({ code: 'rejected', message: 'ret', retryable: false }, 403) : reply(device('active')));
  const runtime = new AppRuntime(transport, secrets);
  await render(<PairingScreen runtime={runtime} />);
  await scan(offerText(offer()));
  await act(async () => { renderer.root.findByProps({ testID: 'pair-device-name' }).props.onChangeText('Test telefonu'); });
  await press(button('start-pairing'));
  expect(contains(tr.ui.waiting)).toBe(true);
  await act(async () => { await jest.advanceTimersByTimeAsync(2100); });
  expect(contains(result === 'active' ? tr.ui.paired : tr.pairing[result])).toBe(true);
  if (result === 'active') { expect(secrets.save).toHaveBeenCalledWith(expect.objectContaining({ device_id: DEVICE_ID })); }
});

test('QR süresi eşleştirme başlamadan dolarsa istek gönderilmez', async () => {
  jest.useFakeTimers();
  const transport = fakeTransport();
  await render(<PairingScreen runtime={new AppRuntime(transport, fakeSecrets())} />);
  await scan(offerText(offer({ exp: Math.floor(Date.now() / 1000) + 1 })));
  await act(async () => { await jest.advanceTimersByTimeAsync(2000); });
  await press(button('start-pairing'));
  expect(contains(tr.pairing.expired)).toBe(true);
  expect(transport.request).not.toHaveBeenCalled();
});

test('onay beklemesi QR süresinden bağımsız olarak 10 dakika sonra sona erer', async () => {
  jest.useFakeTimers();
  const transport = fakeTransport();
  transport.request.mockImplementation(async method => method === 'POST'
    ? reply({ device_id: DEVICE_ID, token: TOKEN, server_id: info.id, state: 'pending', kind: 'phone' })
    : reply(device('pending')));
  await render(<PairingScreen runtime={new AppRuntime(transport, fakeSecrets())} />);
  await scan(offerText(offer({ exp: Math.floor(Date.now() / 1000) + 1 })));
  await press(button('start-pairing'));
  await act(async () => { await jest.advanceTimersByTimeAsync(599_999); });
  expect(contains(tr.ui.waiting)).toBe(true);
  await act(async () => { await jest.advanceTimersByTimeAsync(1); });
  expect(contains(tr.pairing.expired)).toBe(true);
});

test('kamera izni reddi ayarlar açıklamasını gösterir', async () => {
  permission.mockReturnValue({ hasPermission: false, canRequestPermission: true, requestPermission: jest.fn().mockResolvedValue(false) } as never);
  const settings = jest.spyOn(Linking, 'openSettings').mockResolvedValue();
  await render(<PairingScreen runtime={new AppRuntime(fakeTransport(), fakeSecrets())} />);
  await press(action(tr.ui.requestCamera));
  expect(contains(tr.ui.deniedCamera)).toBe(true);
  await press(action(tr.ui.openSettings));
  expect(settings).toHaveBeenCalled();
  settings.mockRestore();
});

test('çekimler zorunlu açıları tamamlayınca gönderilir ve kuyrukta doğru etiketleri taşır', async () => {
  const transport = fakeTransport();
  transport.fileSize.mockResolvedValue(200000);
  transport.request.mockResolvedValue(reply(device('active')));
  const secrets = fakeSecrets(); await secrets.save(info);
  const runtime = new AppRuntime(transport, secrets);
  runtime.setForeground(false);
  await runtime.initialize(); await runtime.newCapture();
  let count = 0;
  const saveToTemporaryFileAsync = jest.fn(async () => `/private/photo-${++count}.jpg`);
  const saveToCameraRoll = jest.fn();
  photoOutput.mockReturnValue({ capturePhoto: jest.fn(async () => ({ width: 4000, height: 3000, saveToTemporaryFileAsync, saveToCameraRoll, dispose: jest.fn() })) } as never);
  function Capture() { const snapshot = React.useSyncExternalStore(runtime.subscribe, () => runtime.snapshot); return <CaptureScreen runtime={runtime} snapshot={snapshot} />; }
  await render(<Capture />);
  const take = async () => { await act(async () => { button('camera').props.onStarted(); }); await press(button('take-photo')); };
  expect(button('send-capture').props.disabled).toBe(true);
  await take(); await press(button('retake-photo'));
  expect(transport.deleteFile).toHaveBeenCalledWith('/private/photo-1.jpg');
  await take(); await press(button('use-photo'));
  await press(action(tr.ui.skip)); await press(action(tr.ui.skip));
  await take(); await press(button('use-photo'));
  expect(button('send-capture').props.disabled).toBe(true);
  await take(); await press(button('use-photo'));
  expect(button('send-capture').props.disabled).toBe(false);
  const captureId = runtime.snapshot.draft?.capture_id;
  await press(button('send-capture'));
  expect(runtime.snapshot.queue.items.map(({ kind, view, capture_id }) => ({ kind, view, capture_id }))).toEqual([
    { kind: 'photo', view: 'front', capture_id: captureId }, { kind: 'photo', view: 'left_profile', capture_id: captureId }, { kind: 'photo', view: 'right_profile', capture_id: captureId },
  ]);
  expect(saveToCameraRoll).not.toHaveBeenCalled();
  runtime.dispose();
});

test('kuyruk yüzdesini ve bağlantı bekleme durumunu gösterir', async () => {
  const runtime = new AppRuntime(fakeTransport(), fakeSecrets());
  const item = { id: '1', path: '/private/x', kind: 'photo' as const, view: 'front' as const, capture_id: 'id', size: 100, sha256: '', upload_id: null, offset: 42, chunk_size: 10, state: 'waiting' as const, restarts: 0, recreate: false, percent: 42.9 };
  await render(<QueueScreen runtime={runtime} snapshot={{ ...runtime.snapshot, queue: { status: 'waiting', items: [item] } }} />);
  expect(contains(tr.ui.waitingNetwork)).toBe(true);
  expect(renderer.root.findAllByType(Text).some(node => Array.isArray(node.props.children) && node.props.children.join('').includes('%42'))).toBe(true);
  expect(renderer.root.findByProps({ accessibilityRole: 'progressbar' }).props.accessibilityValue.now).toBe(42);
});

test('başarısız dosyalar ayrı ayrı yeniden denenir ve onayla silinir', async () => {
  const transport = fakeTransport();
  const secrets = fakeSecrets(); await secrets.save(info);
  const items = ['01', '02'].map(id => ({ id: id.repeat(16), path: `/private/${id}.jpg`, kind: 'photo', view: 'front', capture_id: 'id', size: 10, sha256: SHA256, upload_id: null, offset: 0, chunk_size: 10, state: 'failed', restarts: 1, recreate: false, error: 'uploadFailed' }));
  await transport.writeAppFile('upload-queue-v1.json', JSON.stringify({ version: 1, blocked: false, items }));
  const runtime = new AppRuntime(transport, secrets); runtime.setForeground(false); await runtime.initialize();
  function Queue() { const snapshot = React.useSyncExternalStore(runtime.subscribe, () => runtime.snapshot); return <QueueScreen runtime={runtime} snapshot={snapshot} />; }
  await render(<Queue />);
  await press(button(`retry-${items[0].id}`));
  expect(runtime.snapshot.queue.items.map(item => item.state)).toEqual(['queued', 'failed']);
  const alert = jest.spyOn(Alert, 'alert').mockImplementation(() => {});
  await press(button(`discard-${items[1].id}`));
  expect(transport.deleteFile).not.toHaveBeenCalledWith(items[1].path);
  await act(async () => { alert.mock.calls[0][2]?.find(choice => choice.style === 'destructive')?.onPress?.(); });
  expect(transport.deleteFile).toHaveBeenCalledWith(items[1].path);
  expect(runtime.snapshot.queue.items.map(item => item.id)).toEqual([items[0].id]);
  alert.mockRestore(); runtime.dispose();
});

test('kuyruktaki tüm hatalı dosyalar yeniden denemeye alınabilir', async () => {
  const transport = fakeTransport();
  const secrets = fakeSecrets(); await secrets.save(info);
  const items = ['01', '02'].map(id => ({ id: id.repeat(16), path: `/private/${id}.jpg`, kind: 'photo', view: 'front', capture_id: 'id', size: 10, sha256: SHA256, upload_id: null, offset: 0, chunk_size: 10, state: 'failed', restarts: 1, recreate: false, error: 'uploadFailed' }));
  await transport.writeAppFile('upload-queue-v1.json', JSON.stringify({ version: 1, blocked: false, items }));
  const runtime = new AppRuntime(transport, secrets); runtime.setForeground(false); await runtime.initialize();
  await runtime.retryQueue();
  expect(runtime.snapshot.queue.items.map(item => item.state)).toEqual(['queued', 'queued']);
  runtime.dispose();
});

test('eşleşme ekranında ve uygulama durumunda kod veya belirteç gösterilmez', async () => {
  jest.useFakeTimers();
  const transport = fakeTransport();
  transport.request.mockImplementation(async method => method === 'POST'
    ? reply({ device_id: DEVICE_ID, token: TOKEN, server_id: info.id, state: 'pending', kind: 'phone' })
    : reply(device('active')));
  const runtime = new AppRuntime(transport, fakeSecrets());
  await render(<PairingScreen runtime={runtime} />);
  const qr = offer();
  await scan(offerText(qr)); await press(button('start-pairing'));
  expect(JSON.stringify(runtime.pairing.snapshot)).not.toContain(qr.code);
  await act(async () => { await jest.advanceTimersByTimeAsync(2100); });
  expect(JSON.stringify(runtime.pairing.snapshot)).not.toContain(TOKEN);
  expect(JSON.stringify(renderer.toJSON())).not.toContain(TOKEN);
  expect(JSON.stringify(renderer.toJSON())).not.toContain(qr.code);
  await act(async () => { await runtime.finishPairing(); });
  expect(JSON.stringify(runtime.snapshot)).not.toContain(TOKEN);
  runtime.dispose();
});

test('eşleşmeyi kaldırma onayı belirteci ve bekleyen dosyaları siler', async () => {
  const transport = fakeTransport(); transport.request.mockResolvedValue(reply(device('active')));
  const secrets = fakeSecrets(); await secrets.save(info);
  const runtime = new AppRuntime(transport, secrets); runtime.setForeground(false); await runtime.initialize();
  await runtime.newCapture();
  for (const [view, path] of [['front', '/private/on.jpg'], ['left_profile', '/private/sol.jpg'], ['right_profile', '/private/sag.jpg']] as const) {
    await runtime.trackMedia(path); await runtime.acceptPhoto(view, path);
  }
  await runtime.submitCapture(); await runtime.trackMedia('/private/bekleyen.jpg');
  const alert = jest.spyOn(Alert, 'alert').mockImplementation(() => {});
  await render(<SettingsScreen runtime={runtime} snapshot={runtime.snapshot} />);
  await press(button('unpair'));
  expect(secrets.clear).not.toHaveBeenCalled();
  const choices = alert.mock.calls[0][2];
  await act(async () => { choices?.find(choice => choice.style === 'destructive')?.onPress?.(); });
  expect(secrets.clear).toHaveBeenCalled();
  expect(transport.deleteFile).toHaveBeenCalledWith('/private/bekleyen.jpg');
  expect(transport.deleteFile).toHaveBeenCalledWith('/private/on.jpg');
  expect(transport.deleteFile).toHaveBeenCalledWith('/private/sol.jpg');
  expect(transport.deleteFile).toHaveBeenCalledWith('/private/sag.jpg');
  expect(runtime.snapshot.route).toBe('pairing');
  alert.mockRestore(); runtime.dispose();
});

test.each([false, true])('AppShell kayıtlı eşleşme %s iken doğru ekranı açar', async paired => {
  keychain.getGenericPassword.mockResolvedValue(paired ? { username: 'phone', password: JSON.stringify(info), service: 'test' } as never : false);
  const native = require('../../src/native/NativeNasoLink').default;
  Object.assign(native, fakeTransport());
  native.request.mockResolvedValue(reply(device('active')));
  await render(<AppShell />);
  for (let attempt = 0; attempt < 30 && !contains(paired ? tr.ui.newCapture : tr.ui.pairTitle); attempt += 1) {
    await act(async () => { await new Promise<void>(resolve => setTimeout(() => resolve(), 10)); });
  }
  expect(contains(paired ? tr.ui.newCapture : tr.ui.pairTitle)).toBe(true);
});
