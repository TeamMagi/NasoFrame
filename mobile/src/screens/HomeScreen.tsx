import React, { useState } from 'react';
import { Text } from 'react-native';
import type { AppRuntime, AppSnapshot } from '../app/runtime';
import { Action, Card, Page, styles } from '../components/ui';
import { tr } from '../i18n/tr';

export function HomeScreen({ runtime, snapshot }: { runtime: AppRuntime; snapshot: AppSnapshot }) {
  const [busy, setBusy] = useState(false);
  return <Page title={tr.ui.appName}>
    <Card>
      <Text style={styles.text}>{tr.ui.computer} · {snapshot.info?.id.slice(0, 8)}</Text>
      <Text style={styles.text}>{tr.ui[snapshot.connection]}</Text>
      <Text style={styles.muted}>{tr.ui.sameWifi}</Text>
      <Action secondary label={tr.ui.retry} onPress={() => { void runtime.refreshConnection(); }} />
    </Card>
    <Action label={tr.ui.newCapture} disabled={busy || snapshot.connection !== 'connected'} onPress={() => {
      setBusy(true); void runtime.newCapture().catch(error => runtime.report(error)).finally(() => setBusy(false));
    }} />
    <Card>
      <Text style={styles.text}>{tr.ui.queue}: {snapshot.queue.items.length} {tr.ui.files}</Text>
      <Action secondary label={tr.ui.queue} onPress={() => runtime.navigate('queue')} />
    </Card>
    <Action secondary label={tr.ui.settings} onPress={() => runtime.navigate('settings')} />
    <Text style={styles.muted}>{tr.ui.privacy}</Text>
  </Page>;
}
