import { useEffect, useState } from 'react';
import headUrl from '../../fixtures/synthetic-head/head.glb?url';
import rigUrl from '../../fixtures/synthetic-head/head.rig.json?url';
import fixtureRig from '../../fixtures/synthetic-head/head.rig.json';
import { ApiError } from '../api';
import { useApi } from '../api/ApiContext';
import { checkRigMapping, loadModel, ModelError, type LoadedModel, type ModelErrorCode } from './loadModel';

export type ViewerSource = { kind: 'job'; jobId: string } | { kind: 'sample' } | { kind: 'file'; file: File } | null;
export type ViewerReason = 'not_ready' | 'job_failed' | 'not_found' | 'missing_result' | 'network' | ModelErrorCode;
export type ViewerModelState = { status: 'idle' } | { status: 'loading' } | {
  status: 'ready'; model: LoadedModel; rig: unknown | null; glbToRig: Uint32Array; rigVertexCount: number;
} | { status: 'error'; reason: ViewerReason };

export function useViewerModel(source: ViewerSource, attempt = 0): ViewerModelState {
  const api = useApi();
  const [state, setState] = useState<ViewerModelState>({ status: 'idle' });
  const kind = source?.kind;
  const jobId = source?.kind === 'job' ? source.jobId : null;
  const file = source?.kind === 'file' ? source.file : null;

  useEffect(() => {
    if (state.status !== 'ready') return;
    const model = state.model;
    return () => { queueMicrotask(() => model.dispose()); };
  }, [state]);

  useEffect(() => {
    const controller = new AbortController();
    if (!kind) { setState({ status: 'idle' }); return () => controller.abort(); }
    setState({ status: 'loading' });
    async function run() {
      let model: LoadedModel | null = null;
      try {
        let bytes: ArrayBuffer;
        let result = null;
        if (kind === 'job' && jobId !== null) {
          const job = await api.getJob(jobId, controller.signal);
          if (controller.signal.aborted) return;
          if (job.state !== 'succeeded') {
            if (!controller.signal.aborted) setState({ status: 'error', reason: job.state === 'failed' || job.state === 'cancelled' ? 'job_failed' : 'not_ready' });
            return;
          }
          if (!job.result) { if (!controller.signal.aborted) setState({ status: 'error', reason: 'missing_result' }); return; }
          result = job.result;
          bytes = await api.getGlb(jobId, controller.signal);
        } else if (kind === 'sample') {
          const response = await fetch(headUrl, { signal: controller.signal });
          if (!response.ok) throw new Error('Örnek model yüklenemedi.');
          bytes = await response.arrayBuffer();
        } else if (kind === 'file' && file) bytes = await file.arrayBuffer();
        else return;
        if (controller.signal.aborted) return;
        model = await loadModel(bytes);
        if (result) checkRigMapping(model.vertexCount, result);
        if (controller.signal.aborted) { model.dispose(); return; }
        let rig: unknown | null = null;
        if (kind === 'sample' || result?.template_hash === fixtureRig.template_hash) {
          const response = await fetch(rigUrl, { signal: controller.signal });
          if (!response.ok) throw new Error('Örnek rig yüklenemedi.');
          rig = await response.json();
        }
        if (controller.signal.aborted) { model.dispose(); return; }
        const glbToRig = result ? Uint32Array.from(result.glb_to_rig_vertex)
          : Uint32Array.from({ length: model.vertexCount }, (_, index) => index);
        setState({ status: 'ready', model, rig, glbToRig, rigVertexCount: result?.rig_vertex_count ?? model.vertexCount });
      } catch (error) {
        model?.dispose();
        if (controller.signal.aborted) return;
        const reason: ViewerReason = error instanceof ModelError ? error.code : error instanceof ApiError && error.status === 404 ? 'not_found' : 'network';
        setState({ status: 'error', reason });
      }
    }
    void run();
    return () => controller.abort();
  }, [api, kind, jobId, file, attempt]);
  return state;
}
