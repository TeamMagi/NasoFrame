import React from 'react';
import { StyleSheet, View } from 'react-native';
import type { View as ClinicalView } from '../core/captureSet';
import { styles } from './ui';

export function CaptureGuide({ view }: { view: ClinicalView }) {
  const profile = view.includes('profile');
  const oblique = view.includes('oblique');
  const right = view.startsWith('right');
  return <View pointerEvents="none" style={styles.overlay}>
    <View style={guide.frame} />
    <View style={[guide.head, profile && guide.profile, oblique && guide.oblique, view === 'basal' && guide.basal]}>
      {(profile || oblique) && <View style={[guide.nose, right ? guide.right : guide.left]} />}
      <View style={guide.center} />
    </View>
    <View style={guide.shoulders} />
  </View>;
}
const guide = StyleSheet.create({
  frame: { position: 'absolute', width: '85%', height: '90%', borderWidth: 1, borderColor: '#ffffff88', borderRadius: 22 },
  head: { width: 145, height: 205, borderWidth: 3, borderColor: '#91f0e5', borderRadius: 90 },
  profile: { width: 115 }, oblique: { width: 130 }, basal: { height: 145, width: 175, transform: [{ rotate: '90deg' }] },
  nose: { position: 'absolute', top: 85, width: 27, height: 27, borderTopWidth: 3, borderRightWidth: 3, borderColor: '#91f0e5' },
  right: { right: -17, transform: [{ rotate: '45deg' }] }, left: { left: -17, transform: [{ rotate: '-135deg' }] },
  center: { position: 'absolute', height: '100%', left: '50%', borderLeftWidth: 1, borderColor: '#91f0e588' },
  shoulders: { width: 230, height: 55, borderTopWidth: 3, borderColor: '#91f0e5', borderTopLeftRadius: 90, borderTopRightRadius: 90, marginTop: 10 },
});
