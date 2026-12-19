import React, { useEffect, useRef, useState } from 'react';
import { Platform, StyleSheet, Text, TextInput, View } from 'react-native';
import { Camera, isScannedCode, useCameraDevice, useObjectOutput, usePhotoOutput } from 'react-native-vision-camera';
import NativeNasoLink from '../native/NativeNasoLink';
import type { AppRuntime } from '../app/runtime';
import { parseOffer, OfferError } from '../core/offer';
import type { PairingState } from '../core/pairing';
import { isLabel } from '../core/validation';
import { CameraAccess, useForeground } from '../components/CameraAccess';
import { Action, Notice, Page, styles } from '../components/ui';
import { tr } from '../i18n/tr';

function Scanner({ onScan }: { onScan: (text: string) => void }) {
  const device = useCameraDevice('back');
  const active = useForeground();
  const [error, setError] = useState(false);
  const output = useObjectOutput({ types: ['qr'], onObjectsScanned: objects => {
    const code = objects.find(isScannedCode);
    if (code?.value) { onScan(code.value); }
  } });
  if (!device) { return <Notice>{tr.ui.cameraUnavailable}</Notice>; }
  if (error) { return <><Notice>{tr.ui.cameraError}</Notice><Action label={tr.ui.retry} onPress={() => setError(false)} /></>; }
  return <View style={styles.camera}>
    <Camera style={StyleSheet.absoluteFill} device={device} outputs={[output]} isActive={active} torchMode="off" onError={() => setError(true)} />
    <View pointerEvents="none" style={scanStyles.frame} />
  </View>;
}

function AndroidScanner({ onScan, onInvalid }: { onScan: (text: string) => void; onInvalid: () => void }) {
  const device = useCameraDevice('back');
  const active = useForeground();
  const [started, setStarted] = useState(false);
  const [error, setError] = useState(false);
  const inFlight = useRef(false);
  const handlers = useRef({ onScan, onInvalid });
  handlers.current = { onScan, onInvalid };
  const output = usePhotoOutput({ targetResolution: { width: 1280, height: 960 }, containerFormat: 'jpeg' });

  useEffect(() => {
    if (!active || !started || error || !device) { return; }
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const tick = async () => {
      if (stopped) { return; }
      if (inFlight.current) { timer = setTimeout(tick, 800); return; }
      inFlight.current = true;
      try {
        const photo = await output.capturePhotoToFile({ flashMode: 'off', enableShutterSound: false }, {});
        const text = await NativeNasoLink.decodeQr(photo.filePath);
        if (!stopped && text) {
          stopped = true;
          if (text.startsWith('nasoframe://pair')) { handlers.current.onScan(text); }
          else { handlers.current.onInvalid(); }
        }
      } catch {
        if (!stopped) { stopped = true; setError(true); }
      } finally {
        inFlight.current = false;
        if (!stopped) { timer = setTimeout(tick, 800); }
      }
    };
    timer = setTimeout(tick, 800);
    return () => { stopped = true; clearTimeout(timer); };
  }, [active, started, error, device, output]);

  if (!device) { return <Notice>{tr.ui.cameraUnavailable}</Notice>; }
  if (error) { return <><Notice>{tr.ui.cameraError}</Notice><Action label={tr.ui.retry} onPress={() => { setStarted(false); setError(false); }} /></>; }
  return <View style={styles.camera}>
    <Camera style={StyleSheet.absoluteFill} device={device} outputs={[output]} isActive={active} torchMode="off" onStarted={() => setStarted(true)} onError={() => setError(true)} />
    <View pointerEvents="none" style={scanStyles.frame} />
  </View>;
}

export default function PairingScreen({ runtime }: { runtime: AppRuntime }) {
  const [state, setState] = useState<PairingState>(runtime.pairing.snapshot);
  const [code, setCode] = useState<string | null>(null);
  const codeLocked = useRef(false);
  const [name, setName] = useState(runtime.snapshot.deviceName);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const unsubscribe = runtime.pairing.subscribe(setState);
    return () => { unsubscribe(); runtime.pairing.cancel(); };
  }, [runtime]);

  const scan = (text: string) => {
    if (codeLocked.current) { return; }
    codeLocked.current = true;
    try { parseOffer(text); setCode(text); setError(null); }
    catch (failure) { setError(failure instanceof OfferError ? failure.message : tr.offer.invalid); }
  };
  const reset = () => { setCode(null); setError(null); codeLocked.current = false; setState({ status: 'idle' }); };
  const busy = state.status === 'pairing' || state.status === 'waiting';
  const result = state.status === 'rejected' || state.status === 'expired' || state.status === 'error';
  const start = async () => {
    if (!code || !isLabel(name)) { setError(tr.ui.invalidName); return; }
    try {
      await runtime.saveDeviceName(name);
      await runtime.pairing.run(code, name, Platform.OS === 'ios' ? 'ios' : 'android');
      setCode(null);
    } catch { setError(tr.errors.storage); }
  };
  return <Page title={tr.ui.pairTitle}>
    <Text style={styles.muted}>{tr.ui.sameWifi}</Text>
    {error && <Notice>{error}</Notice>}
    {busy ? <>
      <Text accessibilityRole="header" style={styles.title}>{state.status === 'waiting' ? tr.ui.waiting : tr.pairing.pairing}</Text>
      <Text style={styles.text}>{tr.pairing.waiting}</Text>
      <Action label={tr.ui.cancel} testID="cancel-pairing" onPress={() => { runtime.pairing.cancel(); setCode(null); codeLocked.current = false; }} />
    </> : state.status === 'paired' ? <>
      <Notice>{tr.ui.paired}</Notice>
      <Action label={tr.ui.continue} onPress={() => { void runtime.finishPairing().catch(failure => runtime.report(failure)); }} />
    </> : result ? <>
      <Notice>{state.status === 'error' ? state.error.message : tr.pairing[state.status]}</Notice>
      <Action label={tr.ui.scanAgain} onPress={reset} />
    </> : code ? <>
      <Text style={styles.text}>{tr.ui.scanned}</Text>
      <Text style={styles.text}>{tr.ui.deviceName}</Text>
      <TextInput accessibilityLabel={tr.ui.deviceName} testID="pair-device-name" style={styles.input} value={name} maxLength={64} onChangeText={setName} />
      <Action label={tr.ui.pair} testID="start-pairing" disabled={!isLabel(name)} onPress={() => { void start(); }} />
      <Action secondary label={tr.ui.scanAgain} onPress={reset} />
    </> : <>
      <Text style={styles.text}>{tr.ui.scan}</Text>
      <CameraAccess>
        {!error && (Platform.OS === 'android' ? <AndroidScanner onScan={scan} onInvalid={() => { codeLocked.current = true; setError(tr.offer.invalid); }} /> : <Scanner onScan={scan} />)}
      </CameraAccess>
      {error && <Action label={tr.ui.scanAgain} onPress={reset} />}
    </>}
  </Page>;
}
const scanStyles = StyleSheet.create({ frame: { width: 220, height: 220, borderColor: '#91f0e5', borderWidth: 3, borderRadius: 18 } });
