import React, { useState } from 'react';
import { Alert, Text, TextInput } from 'react-native';
import type { AppRuntime, AppSnapshot } from '../app/runtime';
import { isLabel } from '../core/validation';
import { Action, Notice, Page, styles } from '../components/ui';
import { tr } from '../i18n/tr';

const version = (require('../../package.json') as { version: string }).version;
export function SettingsScreen({ runtime, snapshot }: { runtime: AppRuntime; snapshot: AppSnapshot }) {
  const [name, setName] = useState(snapshot.deviceName);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  return <Page title={tr.ui.settings}>
    <Action secondary label={tr.ui.home} disabled={busy} onPress={() => runtime.navigate('home')} />
    <Text style={styles.text}>{tr.ui.deviceName}</Text>
    <TextInput style={styles.input} accessibilityLabel={tr.ui.deviceName} value={name} maxLength={64} editable={!busy} onChangeText={value => { setName(value); setSaved(false); }} />
    <Action label={tr.ui.save} disabled={busy || !isLabel(name)} onPress={() => {
      setBusy(true); void runtime.saveDeviceName(name).then(() => setSaved(true)).catch(error => runtime.report(error)).finally(() => setBusy(false));
    }} />
    {saved && <Notice>{tr.ui.saved}</Notice>}
    <Action secondary label={tr.ui.unpair} testID="unpair" disabled={busy} onPress={() => Alert.alert(tr.ui.unpairTitle, tr.ui.unpairBody, [
      { text: tr.ui.cancel, style: 'cancel' },
      { text: tr.ui.unpair, style: 'destructive', onPress: () => {
        setBusy(true); void runtime.unpair().catch(error => runtime.report(error)).finally(() => setBusy(false));
      } },
    ])} />
    <Text style={styles.muted}>{tr.ui.version} {version}</Text>
    <Text style={styles.muted}>{tr.ui.privacy}</Text>
  </Page>;
}
