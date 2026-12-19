import React, { lazy, Suspense, useEffect, useState, useSyncExternalStore } from 'react';
import { AppState, BackHandler, StatusBar, Text, View } from 'react-native';
import { SafeAreaProvider, SafeAreaView } from 'react-native-safe-area-context';
import { AppRuntime } from './runtime';
import { Action, Notice, styles } from '../components/ui';
import { HomeScreen } from '../screens/HomeScreen';
import { QueueScreen } from '../screens/QueueScreen';
import { SettingsScreen } from '../screens/SettingsScreen';
import { tr } from '../i18n/tr';

// Ekranlar ilk kullanımda yüklenir; require, Jest'te de (dinamik import desteği olmadan) çalışır.
const PairingScreen = lazy(async () => ({ default: (require('../screens/PairingScreen') as typeof import('../screens/PairingScreen')).default }));
const CaptureScreen = lazy(async () => ({ default: (require('../screens/CaptureScreen') as typeof import('../screens/CaptureScreen')).default }));

export default function AppShell() {
  const [runtime] = useState(() => new AppRuntime());
  const snapshot = useSyncExternalStore(runtime.subscribe, () => runtime.snapshot);
  useEffect(() => {
    void runtime.initialize();
    const appState = AppState.addEventListener('change', state => runtime.setForeground(state === 'active'));
    runtime.setForeground(AppState.currentState === 'active');
    const timer = setInterval(() => {
      if (AppState.currentState === 'active') { void runtime.refreshConnection(); }
    }, 20_000);
    return () => { appState.remove(); clearInterval(timer); runtime.dispose(); };
  }, [runtime]);
  useEffect(() => {
    const subscription = BackHandler.addEventListener('hardwareBackPress', () => {
      if (snapshot.route === 'settings' || snapshot.route === 'queue') { runtime.navigate('home'); return true; }
      return false;
    });
    return () => subscription.remove();
  }, [runtime, snapshot.route]);
  return <SafeAreaProvider><SafeAreaView style={{ flex: 1, backgroundColor: '#f3f7fa' }}>
    <StatusBar barStyle="dark-content" />
    {!snapshot.ready ? <Text style={styles.text}>{tr.ui.loading}</Text> : <>
      {snapshot.error && <View style={{ padding: 16, gap: 10 }}>
        <Notice>{snapshot.error}</Notice>
        <Action label={tr.ui.retry} onPress={() => {
          runtime.clearError();
          void (snapshot.info ? runtime.refreshConnection() : runtime.initialize());
        }} />
      </View>}
      <Suspense fallback={<Text style={styles.text}>{tr.ui.loading}</Text>}>
        {snapshot.route === 'pairing' && !snapshot.error && <PairingScreen runtime={runtime} />}
        {snapshot.route === 'home' && <HomeScreen runtime={runtime} snapshot={snapshot} />}
        {snapshot.route === 'capture' && <CaptureScreen runtime={runtime} snapshot={snapshot} />}
        {snapshot.route === 'queue' && <QueueScreen runtime={runtime} snapshot={snapshot} />}
        {snapshot.route === 'settings' && <SettingsScreen runtime={runtime} snapshot={snapshot} />}
      </Suspense>
    </>}
  </SafeAreaView></SafeAreaProvider>;
}
