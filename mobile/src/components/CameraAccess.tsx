import React, { useEffect, useState } from 'react';
import { AppState, Linking } from 'react-native';
import { useCameraPermission } from 'react-native-vision-camera';
import { tr } from '../i18n/tr';
import { Action, Notice } from './ui';

export function useForeground() {
  const [active, setActive] = useState(AppState.currentState === 'active');
  useEffect(() => {
    const subscription = AppState.addEventListener('change', state => setActive(state === 'active'));
    return () => subscription.remove();
  }, []);
  return active;
}
export function CameraAccess({ children }: React.PropsWithChildren) {
  const { hasPermission, canRequestPermission, requestPermission } = useCameraPermission();
  const [denied, setDenied] = useState(false);
  const [failed, setFailed] = useState(false);
  if (hasPermission) { return <>{children}</>; }
  return <>
    <Notice>{denied || !canRequestPermission ? tr.ui.deniedCamera : tr.ui.cameraPermission}</Notice>
    {failed && <Notice>{tr.ui.cameraError}</Notice>}
    {canRequestPermission && !denied
      ? <Action label={tr.ui.requestCamera} onPress={() => { void requestPermission().then(granted => setDenied(!granted)).catch(() => setFailed(true)); }} />
      : <Action label={tr.ui.openSettings} onPress={() => { void Linking.openSettings().catch(() => setFailed(true)); }} />}
  </>;
}
