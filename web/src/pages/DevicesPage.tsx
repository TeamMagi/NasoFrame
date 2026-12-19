import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import QRCode from 'qrcode';
import { useApi } from '../api/ApiContext';
import { describeApiError } from '../api/errors';
import { ApiError } from '../api/types';
import type { DeviceInfo, PairingResponse } from '../api/types';
import { Button } from '../design';
import styles from '../jobs/Jobs.module.css';

export function DevicesPage() {
  const { t, i18n } = useTranslation();
  const api = useApi();
  const [devices, setDevices] = useState<DeviceInfo[]>([]);
  const [pairing, setPairing] = useState<PairingResponse | null>(null);
  const [qr, setQr] = useState('');
  const [now, setNow] = useState(Date.now());
  const [error, setError] = useState<string | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const [confirm, setConfirm] = useState<{ device: DeviceInfo; action: 'approve' | 'revoke' } | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    let pending = false;
    const load = () => {
      if (pending) return;
      pending = true;
      void api.listDevices(controller.signal).then((items) => {
        if (!controller.signal.aborted) { setDevices(items); setUnavailable(false); }
      }).catch((failure: unknown) => {
        if (controller.signal.aborted) return;
        if (failure instanceof ApiError && failure.kind === 'http' && failure.status === 404 && failure.info?.code === 'not_found') setUnavailable(true);
        else setError(describeApiError(failure).key);
      }).finally(() => { pending = false; });
    };
    load();
    const timer = setInterval(load, 2000);
    return () => { clearInterval(timer); controller.abort(); };
  }, [api]);

  useEffect(() => {
    if (!pairing) return;
    let cancelled = false;
    setQr('');
    void QRCode.toDataURL(pairing.uri).then((url) => { if (!cancelled) setQr(url); }).catch(() => { if (!cancelled) setError('errors.unknown'); });
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => { cancelled = true; clearInterval(timer); };
  }, [pairing]);

  const remaining = pairing ? Math.max(0, Math.ceil(pairing.expires_at - now / 1000)) : 0;
  async function start() {
    setBusy(true); setError(null); setPairing(null); setQr('');
    try { const offer = await api.startPairing('phone'); setNow(Date.now()); setPairing(offer); }
    catch (failure: unknown) { setError(describeApiError(failure).key); }
    finally { setBusy(false); }
  }
  async function execute() {
    if (!confirm || busy) return;
    setBusy(true); setError(null);
    try {
      if (confirm.action === 'approve') await api.approveDevice(confirm.device.id);
      else await api.revokeDevice(confirm.device.id);
      setDevices(await api.listDevices()); setConfirm(null);
    } catch (failure: unknown) { setError(describeApiError(failure).key); }
    finally { setBusy(false); }
  }
  return <div className={styles.page}>
    <h1>{t('pages.devices.title')}</h1>
    <p>{t('devices.instructions')}</p>
    {error && <p role="alert" className={styles.error}>{t(error)}</p>}
    {unavailable ? <p role="status">{t('devices.unavailable')}</p> : <>
      <div><Button onClick={() => void start()} disabled={busy}>{pairing && remaining === 0 ? t('devices.newCode') : t('devices.add')}</Button></div>
      {pairing && remaining > 0 && <div>{qr && <img src={qr} alt={t('devices.qr')} />}<p role="status">{t('devices.remaining', { count: remaining })}</p></div>}
      {pairing && remaining === 0 && <p>{t('devices.expired')}</p>}
      <h2>{t('devices.list')}</h2>
      {devices.length === 0 ? <p>{t('devices.empty')}</p> : <ul className={styles.list}>{devices.map((device) => <li className={styles.row} key={device.id}>
        <div className={styles.details}><strong>{device.name}</strong><span>{device.platform} · {t(`devices.kinds.${device.kind}`)} · {t(`devices.states.${device.state}`)}</span><span>{t('devices.lastSeen')}: {device.last_seen_at ? new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(device.last_seen_at * 1000)) : t('devices.never')}</span></div>
        <Button variant="secondary" disabled={busy} onClick={() => setConfirm({ device, action: device.state === 'pending' ? 'approve' : 'revoke' })}>{t(device.state === 'pending' ? 'devices.approve' : 'devices.revoke')}</Button>
      </li>)}</ul>}
      {confirm && <div role="dialog" aria-label={t('devices.confirmTitle')}><h2>{t('devices.confirmTitle')}</h2><p>{t(confirm.action === 'approve' ? 'devices.confirmApprove' : 'devices.confirmRevoke', { name: confirm.device.name, platform: confirm.device.platform })}</p><Button disabled={busy} onClick={() => void execute()}>{t(confirm.action === 'approve' ? 'devices.approve' : 'devices.revoke')}</Button>{' '}<Button variant="secondary" disabled={busy} onClick={() => setConfirm(null)}>{t('devices.cancel')}</Button></div>}
    </>}
  </div>;
}
