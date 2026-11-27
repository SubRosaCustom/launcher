import { useState } from 'react';
import { copyCrashReport, exportCrashBundle, openCrashReportFolder } from '../api/launcher';
import { getCurrentWindow } from '@tauri-apps/api/window';
import logoImage from '../assets/logo.png';
import '../App.css';

export default function CrashReport() {
  const [status, setStatus] = useState('');
  const [busy, setBusy] = useState(false);

  async function run(action: () => Promise<void>, success: string) {
    setBusy(true);
    try {
      await action();
      setStatus(success);
    } catch (error) {
      setStatus(String(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="viewport">
      <div className="noise-overlay" aria-hidden="true" />
      <section className="launcher-shell crash-report">
        <img className="logo" src={logoImage} alt="Sub Rosa" />
        <h1>Sub Rosa closed unexpectedly</h1>
        <p>Copy the available diagnostics, or save a zip of the report and minidump. The minidump contains game memory, so share it only with people you trust.</p>
        <button
          className="action-btn"
          disabled={busy}
          onClick={() => void run(copyCrashReport, 'Report copied.')}
        >
          Copy report
        </button>
        <button
          className="action-btn"
          disabled={busy}
          onClick={() => void run(async () => void (await exportCrashBundle()), 'Zip saved beside the report.')}
        >
          Save as zip
        </button>
        <button
          className="action-btn"
          disabled={busy}
          onClick={() => void run(openCrashReportFolder, 'Report folder opened.')}
        >
          Open report folder
        </button>
        <button className="action-btn" onClick={() => void getCurrentWindow().close()}>
          Close
        </button>
        <p className="crash-report-status" role="status">{status}</p>
      </section>
    </main>
  );
}
