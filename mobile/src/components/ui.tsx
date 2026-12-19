import React from 'react';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';

export function Action({ label, onPress, disabled = false, testID, secondary = false }: {
  label: string; onPress: () => void; disabled?: boolean; testID?: string; secondary?: boolean;
}) {
  return <Pressable accessibilityRole="button" accessibilityState={{ disabled }} testID={testID}
    disabled={disabled} onPress={onPress} style={[styles.button, secondary && styles.secondary, disabled && styles.disabled]}>
    <Text style={[styles.buttonText, secondary && styles.secondaryText]}>{label}</Text>
  </Pressable>;
}
export function Page({ title, children }: React.PropsWithChildren<{ title: string }>) {
  return <ScrollView style={styles.page} contentContainerStyle={styles.content} keyboardShouldPersistTaps="handled">
    <Text accessibilityRole="header" style={styles.title}>{title}</Text>{children}
  </ScrollView>;
}
export function Notice({ children }: React.PropsWithChildren) {
  return <Text accessibilityRole="alert" style={styles.notice}>{children}</Text>;
}
export const styles = StyleSheet.create({
  page: { flex: 1, backgroundColor: '#f3f7fa' }, content: { padding: 20, gap: 14, flexGrow: 1 },
  title: { fontSize: 26, fontWeight: '700', color: '#153746', marginBottom: 6 },
  text: { fontSize: 16, lineHeight: 24, color: '#203e4d' }, muted: { fontSize: 14, lineHeight: 21, color: '#516975' },
  card: { backgroundColor: '#fff', padding: 16, borderRadius: 16, gap: 10 },
  input: { backgroundColor: '#fff', borderWidth: 1, borderColor: '#6c8793', borderRadius: 10, padding: 14, fontSize: 17, color: '#153746' },
  button: { backgroundColor: '#096978', padding: 16, borderRadius: 12, minHeight: 52, alignItems: 'center' },
  secondary: { backgroundColor: '#e2edf0' }, disabled: { opacity: 0.4 },
  buttonText: { color: '#fff', fontWeight: '600', fontSize: 17 }, secondaryText: { color: '#153746' },
  notice: { backgroundColor: '#fff0d3', color: '#614516', padding: 14, borderRadius: 10, fontSize: 15, lineHeight: 22 },
  camera: { height: 350, borderRadius: 18, overflow: 'hidden', backgroundColor: '#132b34', justifyContent: 'center', alignItems: 'center' },
  overlay: { position: 'absolute', width: '100%', height: '100%', alignItems: 'center', justifyContent: 'center' },
  row: { flexDirection: 'row', gap: 10, flexWrap: 'wrap' },
});
export function Card({ children }: React.PropsWithChildren) { return <View style={styles.card}>{children}</View>; }
