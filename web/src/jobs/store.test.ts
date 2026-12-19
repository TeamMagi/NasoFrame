import { expect, it } from 'vitest';
import type { JobRequest } from '../contracts';
import { jobRequest, rememberJob, sessionJobs } from './store';

it('oturum işlerini 50 ile sınırlar ve tekrar eklenen kimliği yeniler', () => {
  const request: JobRequest = { schema_version: 1, quality: 'fast', media: [] };
  for (let i = 0; i < 50; i++) rememberJob(`bounded-${i}`, request);
  rememberJob('bounded-0', request);
  rememberJob('bounded-50', request);
  expect(sessionJobs()).toHaveLength(50);
  expect(sessionJobs().filter((id) => id === 'bounded-0')).toHaveLength(1);
  expect(jobRequest('bounded-1')).toBeUndefined();
  expect(jobRequest('bounded-0')).toEqual(request);
});
