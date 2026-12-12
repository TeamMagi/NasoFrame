import type { Rig } from '@contracts/Rig';
import { generateHead } from './head';
import { generateRig } from './rig';
import { writeGlb } from './glb';

export function buildSyntheticFixture(): { glb: Uint8Array; rigJson: string; rig: Rig; vertexCount: number } {
  const head = generateHead();
  const rig = generateRig(head);
  return {
    glb: writeGlb(head, { template_hash: rig.template_hash }),
    rigJson: JSON.stringify(rig, null, 2) + '\n', rig, vertexCount: head.positions.length / 3,
  };
}
