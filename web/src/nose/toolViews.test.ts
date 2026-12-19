import { expect, it } from 'vitest';
import { VIEW_ORDER } from '../viewer/views';
import { TOOL_VIEWS } from './toolViews';

it('altı araç geçerli görünümlere eşlenir', () => {
  expect(Object.keys(TOOL_VIEWS).sort()).toEqual(['alar_width', 'bridge_width', 'dorsal_hump', 'nose_length', 'tip_projection', 'tip_rotation']);
  for (const view of Object.values(TOOL_VIEWS)) expect(VIEW_ORDER).toContain(view);
});
