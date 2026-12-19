import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Alert, AppState, BackHandler, Image, StyleSheet, Text, View } from 'react-native';
import { Camera, CommonResolutions, useCameraDevice, usePhotoOutput, useVideoOutput, type Recorder } from 'react-native-vision-camera';
import type { AppRuntime, AppSnapshot } from '../app/runtime';
import { captureCompletion, type View as ClinicalView } from '../core/captureSet';
import { CameraAccess, useForeground } from '../components/CameraAccess';
import { CaptureGuide } from '../components/CaptureGuide';
import { Action, Card, Notice, Page, styles } from '../components/ui';
import { clinicalViews, tr } from '../i18n/tr';

interface PhotoPreview { path: string; small: boolean }
function PhotoCamera({ runtime, view, onPhoto, onBusy }: {
  runtime: AppRuntime; view: ClinicalView; onPhoto: (photo: PhotoPreview) => void; onBusy: (busy: boolean) => void;
}) {
  const device = useCameraDevice('back');
  const active = useForeground();
  const [ready, setReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const mounted = useRef(true);
  useEffect(() => () => { mounted.current = false; }, []);
  const resolution = useMemo(() => device?.getSupportedResolutions('photo').reduce((best, size) =>
    size.width * size.height > best.width * best.height ? size : best, { width: 0, height: 0 }), [device]);
  const output = usePhotoOutput({ targetResolution: resolution?.width ? resolution : CommonResolutions.HIGHEST_4_3,
    containerFormat: 'jpeg', quality: 1, qualityPrioritization: 'quality' });
  const take = async () => {
    if (!ready || busy) { return; }
    setBusy(true); onBusy(true);
    let path: string | undefined;
    try {
      const photo = await output.capturePhoto({ flashMode: 'off' }, {});
      try {
        path = await photo.saveToTemporaryFileAsync();
        await runtime.trackMedia(path);
        const size = await runtime.transport.fileSize(path);
        const expected = resolution ? resolution.width * resolution.height : 12_000_000;
        const small = photo.width * photo.height < expected * 0.8 || size < 100_000;
        if (mounted.current) { onPhoto({ path, small }); }
        else { await runtime.deleteMedia(path); }
      } finally { photo.dispose(); }
    } catch {
      if (path) { try { await runtime.deleteMedia(path); } catch { runtime.report(null); } }
      if (mounted.current) { setError(true); }
    } finally { if (mounted.current) { setBusy(false); } onBusy(false); }
  };
  if (!device) { return <Notice>{tr.ui.cameraUnavailable}</Notice>; }
  return <>
    {error ? <><Notice>{tr.ui.cameraError}</Notice><Action label={tr.ui.retry} onPress={() => { setError(false); setReady(false); }} /></> : <View style={styles.camera}>
      <Camera style={StyleSheet.absoluteFill} device={device} outputs={[output]} constraints={[{ resolutionBias: output }]}
        isActive={active} torchMode="off" onStarted={() => setReady(true)} onStopped={() => setReady(false)} onError={() => { setError(true); setReady(false); }} />
      <CaptureGuide view={view} />
    </View>}
    <Action label={tr.ui.takePhoto} testID="take-photo" disabled={!active || !ready || busy || error} onPress={() => { void take(); }} />
  </>;
}

function VideoCamera({ runtime, onVideo, onBusy }: {
  runtime: AppRuntime; onVideo: (path: string, duration: number) => void; onBusy: (busy: boolean) => void;
}) {
  const device = useCameraDevice('back');
  const active = useForeground();
  const output = useVideoOutput({ enableAudio: false, fileType: 'mp4', targetResolution: CommonResolutions.FHD_16_9 });
  const recorder = useRef<Recorder | null>(null);
  const mounted = useRef(true);
  const duration = useRef(0);
  const starting = useRef(false);
  const [ready, setReady] = useState(false);
  const [recording, setRecording] = useState(false);
  const [seconds, setSeconds] = useState(0);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const subscription = AppState.addEventListener('change', state => {
      if (state !== 'active') {
        const current = recorder.current;
        recorder.current = null;
        if (current) { void current.cancelRecording().catch(() => runtime.report(null)); }
        setRecording(false); onBusy(false);
      }
    });
    return () => {
      mounted.current = false; subscription.remove();
      const current = recorder.current;
      recorder.current = null;
      if (current) { void current.cancelRecording().catch(() => runtime.report(null)); }
    };
  }, [runtime, onBusy]);
  useEffect(() => {
    if (!recording) { return; }
    const timer = setInterval(() => {
      if (recorder.current) { duration.current = recorder.current.recordedDuration; setSeconds(duration.current); }
    }, 150);
    return () => clearInterval(timer);
  }, [recording]);
  const start = async () => {
    if (!ready || starting.current || recorder.current) { return; }
    starting.current = true; onBusy(true); setError(null);
    let current: Recorder | null = null;
    try {
      // v5: kodek Camera prop'u veya RecorderSettings alanı değildir.
      await output.setOutputSettings({ codec: 'h264' });
      current = await output.createRecorder({ maxDuration: 8 });
      await runtime.trackMedia(current.filePath);
      if (!mounted.current || AppState.currentState !== 'active') { await current.cancelRecording(); onBusy(false); return; }
      recorder.current = current;
      duration.current = 0; setSeconds(0);
      await current.startRecording((path, reason) => {
        if (recorder.current !== current) { return; }
        recorder.current = null;
        setRecording(false); onBusy(false);
        const length = reason === 'max-duration-reached' ? 8 : duration.current;
        if (length < 5 || length > 10 || !mounted.current) {
          void runtime.deleteMedia(path).catch(() => runtime.report(null));
          if (mounted.current) { setError(tr.ui.videoInvalid); }
          return;
        }
        onVideo(path, length);
      }, () => {
        recorder.current = null;
        if (mounted.current) { setRecording(false); setError(tr.ui.videoInvalid); }
        onBusy(false);
        if (current) { void runtime.deleteMedia(current.filePath).catch(() => runtime.report(null)); }
      });
      if (recorder.current === current && mounted.current) { setRecording(true); }
    } catch {
      recorder.current = null;
      if (current) {
        try { await current.cancelRecording(); await runtime.deleteMedia(current.filePath); } catch { runtime.report(null); }
      }
      if (mounted.current) { setRecording(false); setError(tr.ui.videoCodec); }
      onBusy(false);
    } finally { starting.current = false; }
  };
  const stop = async () => {
    const current = recorder.current;
    if (!current || current.recordedDuration < 5) { return; }
    duration.current = current.recordedDuration;
    try { await current.stopRecording(); } catch { setError(tr.ui.videoInvalid); }
  };
  if (!device) { return <Notice>{tr.ui.cameraUnavailable}</Notice>; }
  return <>
    {error && <Notice>{error}</Notice>}
    <View style={styles.camera}>
      <Camera style={StyleSheet.absoluteFill} device={device} outputs={[output]} isActive={active}
        torchMode="off" onStarted={() => setReady(true)} onStopped={() => setReady(false)} onError={() => { setError(tr.ui.cameraError); setReady(false); }} />
      <CaptureGuide view="front" />
    </View>
    {recording ? <>
      <Text style={styles.text}>{tr.ui.recording} · {seconds.toFixed(1)} {tr.ui.seconds}</Text>
      <Action label={tr.ui.stopVideo} disabled={seconds < 5} onPress={() => { void stop(); }} />
    </> : <Action label={tr.ui.startVideo} disabled={!ready || !active} onPress={() => { void start(); }} />}
  </>;
}

export default function CaptureScreen({ runtime, snapshot }: { runtime: AppRuntime; snapshot: AppSnapshot }) {
  const [step, setStep] = useState(0);
  const [photo, setPhoto] = useState<PhotoPreview | null>(null);
  const [video, setVideo] = useState<{ path: string; duration: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [locked, setLocked] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const draft = snapshot.draft;
  const view = clinicalViews[step];
  const discard = () => Alert.alert(tr.ui.discardTitle, tr.ui.discardBody, [
    { text: tr.ui.cancel, style: 'cancel' },
    { text: tr.ui.discard, style: 'destructive', onPress: () => {
      setBusy(true); void runtime.discardCapture().catch(failure => runtime.report(failure)).finally(() => setBusy(false));
    } },
  ]);
  useEffect(() => {
    const subscription = BackHandler.addEventListener('hardwareBackPress', () => {
      if (!busy && !submitting) { discard(); }
      return true;
    });
    return () => subscription.remove();
  });
  if (!draft) { return null; }
  const act = (operation: () => Promise<void>) => {
    setBusy(true); setError(null);
    void operation().catch(() => setError(tr.errors.capture)).finally(() => setBusy(false));
  };
  const instructions: Record<ClinicalView, string> = {
    front: clinicalViews[0].instruction, left_oblique: tr.ui.leftOblique, right_oblique: tr.ui.rightOblique,
    left_profile: tr.ui.leftProfile, right_profile: tr.ui.rightProfile, basal: tr.ui.basal,
  };
  return <Page title={tr.ui.captureTitle}>
    <Text style={styles.muted}>{tr.ui.quality}</Text>
    {error && <Notice>{error}</Notice>}
    {view ? <>
      <Text style={styles.title}>{step + 1}/6 · {view.name}</Text>
      <Text style={styles.text}>{view.required ? tr.ui.required : tr.ui.optional} · {instructions[view.id]}</Text>
      {photo ? <>
        <Image accessibilityLabel={view.name} source={{ uri: `file://${photo.path}` }} style={styles.camera} resizeMode="contain" />
        {photo.small && <Notice>{tr.ui.smallPhoto}</Notice>}
        <Action secondary label={tr.ui.retake} testID="retake-photo" disabled={busy} onPress={() => act(async () => { await runtime.deleteMedia(photo.path); setPhoto(null); })} />
        <Action label={tr.ui.usePhoto} testID="use-photo" disabled={busy} onPress={() => act(async () => {
          await runtime.acceptPhoto(view.id, photo.path); setPhoto(null); setStep(step + 1);
        })} />
      </> : <>
        <CameraAccess><PhotoCamera key={view.id} runtime={runtime} view={view.id} onPhoto={setPhoto} onBusy={setBusy} /></CameraAccess>
        {(!view.required || draft.photos[view.id]) && <Action secondary label={draft.photos[view.id] ? tr.ui.next : tr.ui.skip} disabled={busy} onPress={() => setStep(step + 1)} />}
      </>}
    </> : step === 6 ? <>
      <Text style={styles.title}>{tr.ui.videoTitle}</Text>
      <Text style={styles.text}>{tr.ui.videoGuide}</Text>
      {video ? <>
        <Notice>{tr.ui.videoReady} · {video.duration.toFixed(1)} {tr.ui.seconds}</Notice>
        <Action secondary label={tr.ui.retake} disabled={busy} onPress={() => act(async () => { await runtime.deleteMedia(video.path); setVideo(null); })} />
        <Action label={tr.ui.useVideo} disabled={busy} onPress={() => act(async () => { await runtime.acceptVideo(video.path, video.duration); setVideo(null); setStep(7); })} />
      </> : <CameraAccess><VideoCamera runtime={runtime} onVideo={(path, duration) => setVideo({ path, duration })} onBusy={setBusy} /></CameraAccess>}
      {!video && <Action secondary label={tr.ui.skip} disabled={busy} onPress={() => setStep(7)} />}
    </> : <>
      <Text style={styles.title}>{tr.ui.review}</Text>
      {clinicalViews.map(item => <Card key={item.id}>
        <Text style={styles.text}>{draft.photos[item.id] ? '✓ ' : '○ '}{item.name} · {item.required ? tr.ui.required : tr.ui.optional}</Text>
        {draft.photos[item.id] && <Image source={{ uri: `file://${draft.photos[item.id]}` }} style={{ height: 110 }} resizeMode="contain" accessibilityLabel={item.name} />}
        <Action secondary label={draft.photos[item.id] ? tr.ui.retake : tr.ui.takePhoto} disabled={busy || locked} onPress={() => setStep(clinicalViews.indexOf(item))} />
      </Card>)}
      <Action secondary label={draft.video ? tr.ui.videoReady : tr.ui.videoTitle} disabled={busy || locked} onPress={() => setStep(6)} />
    </>}
    <Text style={styles.muted}>{tr.capture.required}</Text>
    <Action label={submitting ? tr.ui.sending : tr.ui.send} testID="send-capture"
      disabled={!captureCompletion(draft).complete || busy || submitting || photo !== null || video !== null}
      onPress={() => {
        setSubmitting(true); setLocked(true); setError(null);
        void runtime.submitCapture().catch(() => { setError(tr.errors.storage); setStep(7); }).finally(() => setSubmitting(false));
      }} />
    <Action secondary label={tr.ui.cancel} disabled={busy || submitting} onPress={discard} />
    <Text style={styles.muted}>{tr.ui.privacy}</Text>
  </Page>;
}
