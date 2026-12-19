import type { JobRequest } from '../contracts';

const jobs = new Map<string, JobRequest>();

export function rememberJob(id: string, request: JobRequest) {
  jobs.delete(id);
  jobs.set(id, structuredClone(request));
  if (jobs.size > 50) {
    const oldest = jobs.keys().next().value;
    if (oldest !== undefined) jobs.delete(oldest);
  }
}
export function sessionJobs() { return [...jobs.keys()].reverse(); }
export function jobRequest(id: string) { return jobs.get(id); }
