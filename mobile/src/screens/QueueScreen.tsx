import React, { useState } from 'react';
import { Alert, Text, View } from 'react-native';
import type { AppRuntime, AppSnapshot } from '../app/runtime';
import { Action, Card, Notice, Page, styles } from '../components/ui';
import { clinicalViews, tr } from '../i18n/tr';

export function QueueScreen({ runtime, snapshot }: { runtime: AppRuntime; snapshot: AppSnapshot }) {
  const [busy, setBusy] = useState(false);
  const labels = { queued: tr.ui.queued, uploading: tr.ui.uploading, waiting: tr.ui.waitingNetwork, failed: tr.ui.failed, complete: tr.ui.confirmed };
  return <Page title={tr.ui.queue}>
    <Action secondary label={tr.ui.home} onPress={() => runtime.navigate('home')} />
    {snapshot.queue.status === 'waiting' && <Notice>{tr.ui.waitingNetwork}</Notice>}
    {snapshot.queue.error && <Notice>{tr.errors[snapshot.queue.error]}</Notice>}
    {snapshot.queue.items.length === 0 && <Text style={styles.text}>{tr.ui.emptyQueue}</Text>}
    {snapshot.queue.items.map((item, index) => <Card key={item.id}>
      <Text style={styles.text}>{index + 1}. {item.kind === 'video' ? tr.ui.videoTitle : clinicalViews.find(view => view.id === item.view)?.name}</Text>
      <Text style={styles.text}>{labels[item.state]} · %{Math.floor(item.percent)}</Text>
      <View accessibilityRole="progressbar" accessibilityValue={{ min: 0, max: 100, now: Math.floor(item.percent) }}
        style={{ height: 6, backgroundColor: '#e2edf0', borderRadius: 3 }}>
        <View style={{ width: `${item.percent}%`, backgroundColor: '#096978', height: 6, borderRadius: 3 }} />
      </View>
      {item.error && <Notice>{tr.errors[item.error]}</Notice>}
      {item.state === 'failed' && <>
        <Action label={tr.ui.retry} testID={`retry-${item.id}`} disabled={busy} onPress={() => {
          setBusy(true); void runtime.retryQueue(item.id).catch(error => runtime.report(error)).finally(() => setBusy(false));
        }} />
        <Action secondary label={tr.ui.discardFile} testID={`discard-${item.id}`} disabled={busy} onPress={() => Alert.alert(tr.ui.discardFileTitle, tr.ui.discardFileBody, [
          { text: tr.ui.cancel, style: 'cancel' },
          { text: tr.ui.discardFile, style: 'destructive', onPress: () => {
            setBusy(true); void runtime.discardQueued(item.id).catch(error => runtime.report(error)).finally(() => setBusy(false));
          } },
        ])} />
      </>}
    </Card>)}
    {snapshot.receipts.map(item => <Card key={item.id}>
      <Text style={styles.text}>{item.kind === 'video' ? tr.ui.videoTitle : clinicalViews.find(view => view.id === item.view)?.name}</Text>
      <Text style={styles.muted}>{tr.ui.deleted}</Text>
    </Card>)}
    {(snapshot.queue.status === 'error' || snapshot.queue.status === 'paused') && <Action label={tr.ui.retryQueue} disabled={busy} onPress={() => {
      setBusy(true); void runtime.retryQueue().catch(error => runtime.report(error)).finally(() => setBusy(false));
    }} />}
    <Text style={styles.muted}>{tr.ui.privacy}</Text>
  </Page>;
}
