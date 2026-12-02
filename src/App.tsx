import { useCallback, useEffect, useRef, useState } from "react";

import { SubmitMedicineSheet } from "./components/SubmitMedicineSheet";
import {
  GEMINI_MODEL_PRESETS,
  OPENCODE_DEFAULT_BASE_URL,
  OPENCODE_MODEL_PRESETS,
  analyzeStrip,
  capturePhoto,
  classifyScanError,
  DEFAULT_SETTINGS,
  checkAppUpdate,
  checkDbUpdate,
  downloadAndInstallAppUpdate,
  downloadFullDatabase,
  ensureDbInstalled,
  getAppRepo,
  getAppVersion,
  installDownloadedUpdate,
  onAppUpdateProgress,
  setAppRepo,
  getDbDownloadState,
  getDbManifestUrl,
  getDbStats,
  getSubmissionSettings,
  haptic,
  isTauri,
  loadSettings,
  onDbProgress,
  providerNeedsKey,
  saveSettings,
  searchMedicine,
  setDbManifestUrl,
  setSubmissionSettings,
} from "./lib/tauriApi";
import type {
  AppUpdateProgress,
  AppUpdateStatus,
  DbStats,
  DbUpdateStatus,
  DownloadProgress,
  InstallTriggerResult,
  Medicine,
  MedicineSummary,
  NotSureInfo,
  NotSureReason,
  ProviderId,
  RecommendedAction,
  ScanErrorKind,
  ScanResult,
  StripExtraction,
  UserSettings,
} from "./types/ipc";

/* ------------------------------------------------------------- constants */

type Language = { code: string; label: string; locale: string };

const LANGUAGES: Language[] = [
  { code: "hi", label: "हिन्दी", locale: "hi-IN" },
  { code: "en", label: "English", locale: "en-IN" },
  { code: "ta", label: "தமிழ்", locale: "ta-IN" },
  { code: "te", label: "తెలుగు", locale: "te-IN" },
  { code: "mr", label: "मराठी", locale: "mr-IN" },
  { code: "bn", label: "বাংলা", locale: "bn-IN" },
  { code: "kn", label: "ಕನ್ನಡ", locale: "kn-IN" },
];

const SAFETY_LINE =
  "Always confirm with your doctor or pharmacist before taking or switching medicines.";

const RELEASE_HINTS: Record<string, string> = {
  SR: "Sustained Release (SR) — do not crush or swap with regular tablets",
  ER: "Extended Release (ER) — swallow whole, do not crush",
  XR: "Extended Release (XR) — swallow whole, do not crush",
  CR: "Controlled Release (CR) — swallow whole, do not crush",
  DT: "Dispersible Tablet (DT) — dissolve in water before taking",
  MD: "Mouth-Dissolving (MD) — place on the tongue to dissolve",
};

type Screen = "home" | "scanning" | "result" | "gate" | "search" | "settings";

type Gate =
  | { kind: "flip"; prompt: string; candidates: Medicine[]; photo: string } // photo is a full data URL
  | { kind: "retake"; tip: string; photo: string }
  | {
      kind: "not_sure";
      info: NotSureInfo;
      /** Full data URLs, oldest first — every photo of this session. */
      photos: string[];
      /** Raw base64 of the same photos, for appending another side. */
      photosBase64: string[];
    }
  | {
      kind: "not_in_database";
      brand: string | null;
      salts: string[];
      strengths: string[];
      photo: string;
    }
  | { kind: "error"; errorKind: ScanErrorKind; message: string };

/** Short badge shown on the thumbnail of the Not Sure screen. */
function notSureBadge(reason: NotSureReason): string {
  switch (reason.reason) {
    case "too_dark":
      return "Too Dark";
    case "heavy_glare":
      return "Shiny Glare";
    case "blurry_or_too_far":
      return "Blurry";
    case "torn_strip_ambiguous":
      return "Torn Strip — Need Back Side";
    case "conflicting_photos":
      return "Photos Do Not Match";
    case "low_confidence":
      return "Name Only Partly Read";
    case "not_in_database":
      return "Not In Our List";
  }
}

/* --------------------------------------------------------------- helpers */

function rupees(value: number): string {
  return `₹${value.toFixed(2)}`;
}

function megabytes(bytes: number | null): string {
  if (!bytes) return "size unknown";
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

const STAGE_TEXT: Record<string, string> = {
  downloading: "Downloading…",
  verifying: "Verifying…",
  extracting: "Unpacking…",
  swapping: "Installing…",
  ready: "Updated!",
  installing: "Installing…",
  done: "Updated!",
};

function languageOf(code: string): Language {
  return LANGUAGES.find((language) => language.code === code) ?? LANGUAGES[1];
}

function errorText(cause: unknown): string {
  const message = cause instanceof Error ? cause.message : String(cause);
  return message.replace(/^Error:\s*/i, "");
}

async function fileToBase64(file: File): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let binary = "";
  const chunk = 0x8000;
  for (let index = 0; index < bytes.length; index += chunk) {
    binary += String.fromCharCode(...bytes.subarray(index, index + chunk));
  }
  return btoa(binary);
}

/** Colour band on the result banner, by therapeutic category. */
function bannerTone(category: string | null): string {
  const text = (category ?? "").toLowerCase();
  if (/sugar|diabet|glyc/.test(text)) return "sugar";
  if (/pressure|\bbp\b|cardiac|heart|cholesterol/.test(text)) return "bp";
  if (/acid|gas|reflux|gastro|ulcer/.test(text)) return "acidity";
  if (/fever|pain|inflamm/.test(text)) return "pain";
  if (/infection|antibiotic|bacteria/.test(text)) return "infection";
  return "other";
}

function releaseHint(releaseType: string): string | null {
  return RELEASE_HINTS[releaseType.trim().toUpperCase()] ?? null;
}

function savingsPercent(brandPrice: number, genericPrice: number): number {
  if (brandPrice <= 0) return 0;
  return Math.max(0, Math.round(((brandPrice - genericPrice) / brandPrice) * 100));
}

function toSaveInput(settings: UserSettings) {
  return {
    apiKey: settings.gemini_api_key,
    opencodeApiKey: settings.opencode_api_key,
    opencodeBaseUrl: settings.opencode_base_url,
    geminiModel: settings.gemini_model,
    opencodeModel: settings.opencode_model,
    activeProvider: (settings.active_provider === "opencode_zen"
      ? "opencode_zen"
      : "gemini") as ProviderId,
    targetLang: settings.target_lang,
  };
}

/* ------------------------------------------------------------------- app */

export default function App() {
  const [screen, setScreen] = useState<Screen>("home");
  const [settings, setSettings] = useState<UserSettings>(DEFAULT_SETTINGS);
  const [stats, setStats] = useState<DbStats | null>(null);
  const [result, setResult] = useState<ScanResult | null>(null);
  const [lastDebug, setLastDebug] = useState<ScanResult | null>(null);
  const [gate, setGate] = useState<Gate | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [progress, setProgress] = useState("");
  /* Database download lives here, not in the Settings sheet: one listener and
     one lock for the whole app, so the sheet cannot start a second run. */
  const [dbDownloading, setDbDownloading] = useState(false);
  const [dbProgress, setDbProgress] = useState<DownloadProgress | null>(null);
  const [dbDownloadError, setDbDownloadError] = useState<string | null>(null);
  /** Photo + extraction handed to the submission sheet, or null when closed. */
  const [submitFor, setSubmitFor] = useState<{
    photo: string;
    extraction: StripExtraction | null;
  } | null>(null);

  const galleryInput = useRef<HTMLInputElement>(null);
  /** Photos of the current strip (front, back, extra angle) merged in one scan. */
  const sessionPhotos = useRef<string[]>([]);
  /** Last photographed side, so a correction can be submitted from the result. */
  const lastPhoto = useRef<string>("");
  /** "Photo 1 saved — now scan the back" pill on the camera screen. */
  const [pendingPhoto, setPendingPhoto] = useState<string | null>(null);
  /** Short coaching line shown on the viewfinder after a Not Sure action. */
  const [viewfinderHint, setViewfinderHint] = useState<string | null>(null);
  const cancelled = useRef(false);
  /** A synchronous double-tap lock: React state is too slow on a phone. */
  const downloadLock = useRef(false);
  /** Last accepted progress event, for seq/percent dedupe. */
  const lastDbEvent = useRef<{ id: number; seq: number; percent: number } | null>(null);

  const refreshStats = useCallback(async () => {
    setStats(await getDbStats());
  }, []);

  useEffect(() => {
    void loadSettings().then(setSettings);
    // A download may already be running (sheet remount, app resume): adopt it.
    void getDbDownloadState()
      .then((state) => {
        setDbDownloading(state.in_progress);
        if (state.progress) setDbProgress(state.progress);
      })
      .catch(() => undefined);
    // First launch only. The Rust single-flight lock plus a per-session temp
    // file stop StrictMode's double mount from downloading the DB twice.
    void (async () => {
      try {
        await ensureDbInstalled();
      } catch (cause) {
        const message = errorText(cause);
        if (!message.includes("DOWNLOAD_ALREADY_IN_PROGRESS")) {
          setDbDownloadError(message);
        }
      }
      await refreshStats();
    })();
  }, [refreshStats]);

  // Registered exactly once at the root; the Settings sheet never listens.
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void onDbProgress((next) => {
      if (disposed) return;
      const previous = lastDbEvent.current;
      const sameRun = previous?.id === next.download_id;
      if (sameRun && next.seq <= previous.seq) return; // out-of-order event
      const percent = sameRun ? Math.max(previous.percent, next.percent) : next.percent;
      lastDbEvent.current = { id: next.download_id, seq: next.seq, percent };
      const finished = next.stage === "ready" || next.stage === "done";
      setDbProgress({ ...next, percent });
      setDbDownloading(!finished);
      if (finished) void refreshStats();
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [refreshStats]);

  const startDbDownload = useCallback(async () => {
    if (downloadLock.current) return;
    downloadLock.current = true;
    setDbDownloadError(null);
    setDbDownloading(true);
    try {
      const next = await downloadFullDatabase();
      setStats(next);
      lastDbEvent.current = null;
      setDbDownloading(false);
      setToast("Database updated");
      await refreshStats();
    } catch (cause) {
      const message = errorText(cause);
      if (message.includes("DOWNLOAD_ALREADY_IN_PROGRESS")) {
        // Another run already owns the channel: keep showing its progress.
        setDbDownloading(true);
      } else {
        setDbDownloading(false);
        setDbDownloadError(message);
        await refreshStats();
      }
    } finally {
      downloadLock.current = false;
    }
  }, [refreshStats]);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 2200);
    return () => window.clearTimeout(timer);
  }, [toast]);

  useEffect(() => {
    if (!viewfinderHint) return;
    const timer = window.setTimeout(() => setViewfinderHint(null), 9000);
    return () => window.clearTimeout(timer);
  }, [viewfinderHint]);

  const persist = useCallback(async (next: UserSettings) => {
    setSettings(next);
    try {
      await saveSettings(toSaveInput(next));
    } catch {
      /* keep the UI responsive; the sheet surfaces real save errors */
    }
  }, []);

  const analyze = useCallback(
    async (images: string[], mime = "image/jpeg") => {
      cancelled.current = false;
      setGate(null);
      setResult(null);
      lastPhoto.current = images[0] ? `data:${mime};base64,${images[0]}` : "";
      setScreen("scanning");
      setProgress("Reading medicine strip…");
      const photos = images.map((image) => `data:${mime};base64,${image}`);
      try {
        const scanResult = await analyzeStrip(images, settings.target_lang);
        if (cancelled.current) return;
        setLastDebug(scanResult);
        if ("Verified" in scanResult.status) {
          setResult(scanResult);
          setScreen("result");
          sessionPhotos.current = [];
          setPendingPhoto(null);
          void haptic("success");
        } else if ("NotSure" in scanResult.status) {
          setGate({
            kind: "not_sure",
            info: scanResult.status.NotSure,
            photos,
            photosBase64: images,
          });
          setScreen("gate");
          void haptic("warning");
        } else if ("FlipStripRequired" in scanResult.status) {
          sessionPhotos.current = images.slice(0, 3);
          setGate({
            kind: "flip",
            prompt: scanResult.status.FlipStripRequired.prompt,
            candidates: scanResult.status.FlipStripRequired.candidates,
            photo: images[0] ? `data:${mime};base64,${images[0]}` : "",
          });
          setScreen("gate");
          void haptic("warning");
        } else if ("NotInDatabase" in scanResult.status) {
          const details = scanResult.status.NotInDatabase;
          setGate({
            kind: "not_in_database",
            brand: details.extracted_brand,
            salts: details.extracted_salts,
            strengths: details.strengths,
            photo: images[0] ? `data:${mime};base64,${images[0]}` : "",
          });
          setScreen("gate");
          void haptic("warning");
        } else {
          setGate({
            kind: "retake",
            tip: scanResult.status.RetakeRequired.tip,
            photo: images[0] ? `data:${mime};base64,${images[0]}` : "",
          });
          setScreen("gate");
          void haptic("warning");
        }
      } catch (cause) {
        if (cancelled.current) return;
        const message = errorText(cause);
        setGate({ kind: "error", errorKind: classifyScanError(message), message });
        setScreen("gate");
        void haptic("warning");
      } finally {
        setProgress("");
      }
    },
    [settings.target_lang]
  );

  const openShutter = useCallback(
    async (options?: { preferTorch?: boolean; hint?: string }) => {
      void haptic("light");
      if (options?.hint) setViewfinderHint(options.hint);
      try {
        const photo = await capturePhoto(options?.preferTorch ?? false);
        // `null` means the camera was closed without a photo: stay put.
        if (!photo) return;
        const previous = sessionPhotos.current.slice(-2);
        sessionPhotos.current = [];
        setPendingPhoto(null);
        await analyze([...previous, photo]);
      } catch (cause) {
        const message = errorText(cause);
        void haptic("warning");
        setGate({ kind: "error", errorKind: classifyScanError(message), message });
        setScreen("gate");
      }
    },
    [analyze]
  );

  /** Keeps the failed photos and opens the camera for the printed salt side. */
  const addBackPhoto = useCallback(() => {
    if (!gate || gate.kind !== "not_sure") return;
    if (gate.photosBase64.length >= 3) {
      setToast("Three photos are enough — start a new scan.");
      return;
    }
    sessionPhotos.current = gate.photosBase64.slice(-2);
    setPendingPhoto(gate.photos[0] ?? null);
    setScreen("home");
    void openShutter({
      hint: "Now photograph the printed salt side of the same strip.",
    });
  }, [gate, openShutter]);

  /** One-tap recovery from the Not Sure screen. */
  const recoverFromNotSure = useCallback(
    (action: RecommendedAction) => {
      setGate(null);
      setScreen("home");
      if (action === "enable_torch_and_retake") {
        void openShutter({
          preferTorch: true,
          hint: "Torch is on. Hold the strip flat and tap the big button.",
        });
        return;
      }
      if (action === "disable_flash_and_tilt") {
        void openShutter({
          hint: "Torch off. Tilt the strip slightly so the foil stops shining.",
        });
        return;
      }
      sessionPhotos.current = [];
      setPendingPhoto(null);
      void openShutter();
    },
    [openShutter]
  );

  const openGallery = useCallback(() => {
    galleryInput.current?.click();
  }, []);

  const onPhotoChosen = useCallback(
    async (event: React.ChangeEvent<HTMLInputElement>) => {
      const file = event.target.files?.[0];
      event.target.value = "";
      if (!file) return;
      try {
        const base64 = await fileToBase64(file);
        const previous = sessionPhotos.current.slice(-2);
        sessionPhotos.current = [];
        setPendingPhoto(null);
        await analyze([...previous, base64], file.type || "image/jpeg");
      } catch (cause) {
        void haptic("warning");
        setGate({ kind: "error", errorKind: "unknown", message: errorText(cause) });
        setScreen("gate");
      }
    },
    [analyze]
  );

  const cancelScan = useCallback(() => {
    cancelled.current = true;
    setProgress("");
    setScreen("home");
  }, []);

  const changeLanguage = useCallback(
    (code: string) => {
      void persist({ ...settings, target_lang: code });
    },
    [persist, settings]
  );

  return (
    <div className="screen">
      <input
        ref={galleryInput}
        type="file"
        accept="image/*"
        style={{ display: "none" }}
        onChange={onPhotoChosen}
      />

      {screen === "home" && (
        <HomeScreen
          settings={settings}
          pendingPhoto={pendingPhoto}
          viewfinderHint={viewfinderHint}
          onLanguage={changeLanguage}
          onShutter={() => void openShutter()}
          onGallery={openGallery}
          onSearch={() => setScreen("search")}
          onSettings={() => setScreen("settings")}
        />
      )}

      {screen === "scanning" && <ScanningOverlay progress={progress} onCancel={cancelScan} />}

      {screen === "result" && result && (
        <ResultScreen
          result={result}
          targetLang={settings.target_lang}
          onScanAnother={() => setScreen("home")}
          onHome={() => setScreen("home")}
          onSubmitCorrection={() =>
            setSubmitFor({
              photo: lastPhoto.current,
              extraction: result.extracted ?? null,
            })
          }
        />
      )}

      {screen === "gate" && gate && (
        <GateScreen
          gate={gate}
          targetLang={settings.target_lang}
          onRetake={() => {
            sessionPhotos.current = [];
            setPendingPhoto(null);
            void openShutter();
          }}
          onFlip={() => {
            void openShutter();
          }}
          onRecover={recoverFromNotSure}
          onAddBack={addBackPhoto}
          onOfflineSearch={() => setScreen("search")}
          onOpenSettings={() => setScreen("settings")}
          onRetry={() => void openShutter()}
          onHome={() => {
            sessionPhotos.current = [];
            setPendingPhoto(null);
            setScreen("home");
          }}
          onSubmit={() =>
            setSubmitFor({
              photo:
                gate.kind === "not_sure"
                  ? (gate.photos[0] ?? lastPhoto.current)
                  : "photo" in gate
                    ? gate.photo
                    : lastPhoto.current,
              extraction: lastDebug?.extracted ?? null,
            })
          }
        />
      )}

      {screen === "search" && <SearchScreen onBack={() => setScreen("home")} />}

      {screen === "settings" && (
        <SettingsSheet
          settings={settings}
          stats={stats}
          lastDebug={lastDebug}
          dbDownloading={dbDownloading}
          dbProgress={dbProgress}
          dbDownloadError={dbDownloadError}
          onDownloadDatabase={() => void startDbDownload()}
          onClose={() => setScreen("home")}
          onSaved={(next) => {
            setSettings(next);
            void getDbStats().then(setStats);
            setScreen("home");
            setToast("Settings saved");
          }}
          onOfflineSearch={() => setScreen("search")}
        />
      )}

      {submitFor && (
        <SubmitMedicineSheet
          photo={submitFor.photo}
          extraction={submitFor.extraction}
          onClose={() => setSubmitFor(null)}
          onToast={setToast}
        />
      )}

      {toast && <div className="toast">{toast}</div>}
    </div>
  );
}

/* ------------------------------------------------------------ screen one */

function HomeScreen({
  settings,
  pendingPhoto,
  viewfinderHint,
  onLanguage,
  onShutter,
  onGallery,
  onSearch,
  onSettings,
}: {
  settings: UserSettings;
  pendingPhoto: string | null;
  viewfinderHint: string | null;
  onLanguage: (code: string) => void;
  onShutter: () => void;
  onGallery: () => void;
  onSearch: () => void;
  onSettings: () => void;
}) {
  return (
    <>
      <header className="topbar">
        <label className="pill-select">
          <span className="visually-hidden">Explanation language</span>
          <select
            value={settings.target_lang}
            onChange={(event) => onLanguage(event.target.value)}
          >
            {LANGUAGES.map((language) => (
              <option key={language.code} value={language.code}>
                {language.label}
              </option>
            ))}
          </select>
        </label>

        <button
          className="icon gear"
          onClick={onSettings}
          aria-label="Settings and provider setup"
        >
          Settings
          {providerNeedsKey(settings) && <span className="dot" aria-hidden="true" />}
        </button>
      </header>

      {pendingPhoto && (
        <div className="session-pill" role="status">
          <img src={pendingPhoto} alt="Photo 1 saved" />
          <span>Photo 1 saved — now scan the back</span>
        </div>
      )}

      <div className="viewfinder">
        <div className="viewfinder-guide">
          <span>
            {viewfinderHint ?? "Place strip inside box. Tilt slightly if shiny."}
          </span>
        </div>
      </div>

      {!isTauri() && (
        <p className="hint">Browser preview: scanning needs the phone app.</p>
      )}

      <div className="thumbzone">
        <button className="capture" onClick={onShutter}>
          Take Photo
        </button>
        <div className="row-2">
          <button className="secondary" onClick={onGallery}>
            From Gallery
          </button>
          <button className="secondary" onClick={onSearch}>
            Offline Search
          </button>
        </div>
      </div>
    </>
  );
}

function ScanningOverlay({ progress, onCancel }: { progress: string; onCancel: () => void }) {
  return (
    <div className="overlay" role="status" aria-live="polite">
      <span className="spinner big" aria-hidden="true" />
      <p className="overlay-title">{progress || "Reading medicine strip…"}</p>
      <p className="overlay-hint">Please wait a few seconds.</p>
      <button className="secondary overlay-cancel" onClick={onCancel}>
        Cancel
      </button>
    </div>
  );
}

/* ----------------------------------------------------------- screen two */

function ResultScreen({
  result,
  targetLang,
  onScanAnother,
  onHome,
  onSubmitCorrection,
}: {
  result: ScanResult;
  targetLang: string;
  onScanAnother: () => void;
  onHome: () => void;
  onSubmitCorrection: () => void;
}) {
  const [listenNote, setListenNote] = useState<string | null>(null);

  if (!("Verified" in result.status)) return null;
  const { medicine, generic_alternative: generic } = result.status.Verified;
  const language = languageOf(targetLang);
  const useText =
    result.explanation_localized ??
    result.purpose_en ??
    medicine?.common_use_en ??
    "No plain-language use is stored for this composition.";
  const category = result.plain_category ?? medicine?.plain_category ?? "Medicine";
  const release = medicine ? releaseHint(medicine.release_type) : null;

  const listen = () => {
    const synth = typeof window !== "undefined" ? window.speechSynthesis : undefined;
    if (!synth) {
      setListenNote("This phone cannot read aloud. Please read the text on screen.");
      return;
    }
    const speech = new SpeechSynthesisUtterance(`${category}. ${useText}`);
    speech.lang = language.locale;
    speech.onerror = () =>
      setListenNote(`No ${language.label} voice is installed on this phone.`);
    setListenNote(null);
    synth.cancel();
    synth.speak(speech);
  };

  return (
    <>
      <div className={`banner tone-${bannerTone(category)}`}>
        <p className="banner-title">{category.toUpperCase()}</p>
        <p className="banner-sub">{result.purpose_en ?? "Purpose read from the strip"}</p>
      </div>

      <button className="listen" onClick={listen}>
        Listen
      </button>
      {listenNote && <p className="hint">{listenNote}</p>}

      <section className="card ok">
        <p className="label">
          {medicine ? "This medicine" : "Identified by salt — brand cut off"}
        </p>
        <p className="value big">{medicine?.brand_name ?? category}</p>
        <p className="value small">
          {medicine?.raw_composition ?? generic?.canonical_salt_key ?? "Composition read"}
        </p>
        {medicine && (
          <div className="row">
            <span className="price mono">{rupees(medicine.price_inr)}</span>
            <span className="value small">{medicine.pack_size}</span>
          </div>
        )}
        {medicine && <p className="hint">{medicine.manufacturer}</p>}
      </section>

      {release && <p className="release-pill">{release}</p>}

      <section className="card">
        <p className="label">What it is used for</p>
        <p className="value">{useText}</p>
        <p className="hint">Shown in {language.label}</p>
      </section>

      {generic && (
        <section className="card savings-card">
          <p className="label">Janaushadhi alternative</p>
          <p className="value">{generic.generic_name}</p>
          <p className="value small">
            {generic.canonical_salt_key} · {generic.release_type} · {generic.unit_size}
          </p>
          <div className="row">
            <span className="value small">Brand {medicine ? rupees(medicine.price_inr) : "—"}</span>
            <span className="value small">Janaushadhi {rupees(generic.mrp_inr)}</span>
          </div>
          {medicine && savingsPercent(medicine.price_inr, generic.mrp_inr) > 0 && (
            <p className="savings">
              Save {rupees(medicine.price_inr - generic.mrp_inr)} per strip —{" "}
              {savingsPercent(medicine.price_inr, generic.mrp_inr)}% cheaper
            </p>
          )}
          <p className="value small mono">Drug code {generic.drug_code}</p>
        </section>
      )}

      {medicine?.safety_caution && (
        <p className="caution">Caution: {medicine.safety_caution}</p>
      )}

      <p className="safety">{SAFETY_LINE}</p>

      <button className="link subtle" onClick={onSubmitCorrection}>
        Wrong medicine? Submit correction
      </button>

      <div className="sticky-action">
        <button className="primary" onClick={onScanAnother}>
          Scan Another Strip
        </button>
        <button className="link" onClick={onHome}>
          Back to camera
        </button>
      </div>
    </>
  );
}

/* --------------------------------------------------------- screen three */

function GateScreen({
  gate,
  targetLang,
  onRetake,
  onFlip,
  onRecover,
  onAddBack,
  onOfflineSearch,
  onOpenSettings,
  onRetry,
  onHome,
  onSubmit,
}: {
  gate: Gate;
  targetLang: string;
  onRetake: () => void;
  onFlip: () => void;
  onRecover: (action: RecommendedAction) => void;
  onAddBack: () => void;
  onOfflineSearch: () => void;
  onOpenSettings: () => void;
  onRetry: () => void;
  onHome: () => void;
  onSubmit: () => void;
}) {
  if (gate.kind === "not_sure") {
    return (
      <NotSureScreen
        info={gate.info}
        photos={gate.photos}
        targetLang={targetLang}
        onRecover={onRecover}
        onAddBack={onAddBack}
        onSubmit={onSubmit}
        onHome={onHome}
      />
    );
  }

  if (gate.kind === "flip") {
    const names = gate.candidates.map((candidate) => candidate.brand_name);
    return (
      <>
        <h1 className="title">Flip the strip</h1>
        {gate.photo && (
          <img className="thumb" src={gate.photo} alt="Photo taken" />
        )}
        <div className="card warn">
          <p className="value">{gate.prompt}</p>
          {names.length > 0 && (
            <p className="value small">Could be {names.join(" or ")}</p>
          )}
        </div>
        <p className="hint">Flip the strip over and take 1 photo of the shiny back.</p>
        <div className="sticky-action">
          <button className="primary" onClick={onFlip}>
            Take Back-Side Photo
          </button>
          <button className="secondary" onClick={onSubmit}>
            Submit this strip as missing
          </button>
          <button className="link" onClick={onHome}>
            Cancel
          </button>
        </div>
      </>
    );
  }

  if (gate.kind === "not_in_database") {
    const salts = gate.salts.length ? gate.salts.join(" + ") : "not read";
    const strengths = gate.strengths.length ? gate.strengths.join(", ") : "not read";
    return (
      <>
        <h1 className="title">Not in this database</h1>
        {gate.photo && <img className="thumb" src={gate.photo} alt="Photo taken" />}
        <div className="card warn">
          <p className="value">
            We could not safely match <strong>{gate.brand ?? "the strip"}</strong>.
          </p>
          <p className="value small">Salt read: {salts}</p>
          <p className="value small">Strength read: {strengths}</p>
        </div>
        <p className="hint">Photo the shiny back side so the salts can be checked.</p>
        <div className="sticky-action">
          <button className="primary" onClick={onFlip}>
            Snap Reverse Foil Side
          </button>
          <button className="secondary" onClick={onSubmit}>
            Submit Missing Medicine
          </button>
          <button className="link" onClick={onOfflineSearch}>
            Offline Search
          </button>
          <button className="link" onClick={onHome}>
            Back to camera
          </button>
        </div>
      </>
    );
  }

  if (gate.kind === "retake") {
    return (
      <>
        <h1 className="title">Retake the photo</h1>
        <div className="card warn">
          <p className="value">{gate.tip}</p>
        </div>
        <ul className="tips">
          <li>Hold the phone flat above the strip.</li>
          <li>Fill the box with the printed name.</li>
          <li>Avoid glare from a tube light.</li>
        </ul>
        <div className="sticky-action">
          <button className="primary" onClick={onRetake}>
            Retake Photo
          </button>
          <button className="secondary" onClick={onSubmit}>
            Not in database? Submit this strip
          </button>
          <button className="link" onClick={onHome}>
            Cancel
          </button>
        </div>
      </>
    );
  }

  const copy: Record<ScanErrorKind, { title: string; body: string }> = {
    auth: {
      title: "Provider key problem",
      body: "AI provider key is missing or invalid.",
    },
    model: {
      title: "Model cannot read photos",
      body: "The selected model cannot read photos. Choose a vision-capable model in Settings.",
    },
    rate: {
      title: "Too many scans",
      body: "Too many scans right now. Wait a few seconds or switch provider in Settings.",
    },
    offline: {
      title: "No internet",
      body: "No internet connection. You can still search medicines offline.",
    },
    unknown: {
      title: "Scan failed",
      body: "Something went wrong while reading the strip. Please try again.",
    },
  };
  const { title, body } = copy[gate.errorKind];

  return (
    <>
      <h1 className="title">{title}</h1>
      <div className="card warn">
        <p className="value">{body}</p>
        <p className="hint mono">{gate.message}</p>
      </div>
      <div className="sticky-action">
        {gate.errorKind === "offline" ? (
          <button className="primary" onClick={onOfflineSearch}>
            Offline Search
          </button>
        ) : gate.errorKind === "rate" ? (
          <>
            <button className="primary" onClick={onRetry}>
              Retry
            </button>
            <button className="secondary" onClick={onOpenSettings}>
              Switch Provider
            </button>
          </>
        ) : (
          <>
            <button className="primary" onClick={onOpenSettings}>
              Open Settings
            </button>
            <button className="secondary" onClick={onRetry}>
              Retry
            </button>
          </>
        )}
        <button className="link" onClick={onHome}>
          Back to camera
        </button>
      </div>
    </>
  );
}

/* ----------------------------------------------------- not sure screen */

/** Amber, zero-blame coaching screen. Never a technical red error screen. */
function NotSureScreen({
  info,
  photos,
  targetLang,
  onRecover,
  onAddBack,
  onSubmit,
  onHome,
}: {
  info: NotSureInfo;
  photos: string[];
  targetLang: string;
  onRecover: (action: RecommendedAction) => void;
  onAddBack: () => void;
  onSubmit: () => void;
  onHome: () => void;
}) {
  const [listenNote, setListenNote] = useState<string | null>(null);
  const headline = info.headline_localized ?? info.headline_en;
  const tip = info.coaching_tip_localized ?? info.coaching_tip_en;
  const language = languageOf(targetLang);
  const badges = photos.map((_, index) => `Photo ${photos.length - index}`);

  const listen = () => {
    const synth = typeof window !== "undefined" ? window.speechSynthesis : undefined;
    if (!synth) {
      setListenNote("This phone cannot read aloud. Please read the tip on screen.");
      return;
    }
    const speech = new SpeechSynthesisUtterance(`${headline}. ${tip}`);
    speech.lang = language.locale;
    speech.onerror = () =>
      setListenNote(`No ${language.label} voice is installed on this phone.`);
    setListenNote(null);
    synth.cancel();
    synth.speak(speech);
  };

  const actionLabel = (action: RecommendedAction): string => {
    switch (action) {
      case "enable_torch_and_retake":
        return "Turn Torch On & Retake";
      case "disable_flash_and_tilt":
        return "Turn Flash Off & Retake";
      case "hold_steady_retake":
        return "Retake Photo";
      case "add_back_photo":
        return info.can_append_photo ? "Photograph the Back Side" : "Start a New Scan";
      case "fresh_scan":
        return "Start a New Scan";
    }
  };

  const runPrimary = () => {
    if (info.recommended_action === "add_back_photo" && info.can_append_photo) {
      onAddBack();
      return;
    }
    onRecover(info.recommended_action);
  };

  const offersSubmission =
    info.reason.reason === "not_in_database" || info.reason.reason === "torn_strip_ambiguous";

  return (
    <>
      <div className="banner tone-notsure">
        <p className="banner-title">NOT SURE YET</p>
        <p className="banner-sub">Let's take a better photo</p>
      </div>

      <h1 className="title">{headline}</h1>

      <div className="notsure-photo">
        {photos[0] && <img className="thumb" src={photos[0]} alt="Photo taken" />}
        <span className="badge badge-new">{notSureBadge(info.reason)}</span>
        {photos.length > 1 && (
          <span className="hint">
            {badges.length} photos in this scan
          </span>
        )}
      </div>

      <div className="card warn">
        <p className="value">{tip}</p>
        {info.reason.reason === "torn_strip_ambiguous" && (
          <p className="value small">
            It could be {info.reason.possible_variants.join(" or ")} — we will not guess.
          </p>
        )}
        {info.reason.reason === "conflicting_photos" && (
          <p className="value small">{info.reason.summary}</p>
        )}
      </div>

      <button className="listen" onClick={listen}>
        Listen
      </button>
      {listenNote && <p className="hint">{listenNote}</p>}

      <div className="sticky-action">
        <button className="primary" onClick={runPrimary}>
          {actionLabel(info.recommended_action)}
        </button>
        {info.can_append_photo && info.recommended_action === "add_back_photo" && (
          <button className="secondary" onClick={() => onRecover("fresh_scan")}>
            Start a New Scan
          </button>
        )}
        {offersSubmission && (
          <button className="secondary" onClick={onSubmit}>
            Submit this strip
          </button>
        )}
        <button className="link" onClick={onHome}>
          Back to camera
        </button>
      </div>
    </>
  );
}

/* -------------------------------------------------------------- search */

function SearchScreen({ onBack }: { onBack: () => void }) {
  const [query, setQuery] = useState("");
  const [rows, setRows] = useState<MedicineSummary[]>([]);
  const [searching, setSearching] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const runSearch = useCallback(async (value: string) => {
    if (!value.trim()) {
      setRows([]);
      return;
    }
    setSearching(true);
    setError(null);
    try {
      setRows(await searchMedicine(value));
    } catch (cause) {
      setError(errorText(cause));
      setRows([]);
    } finally {
      setSearching(false);
    }
  }, []);

  return (
    <>
      <div className="row">
        <h1 className="title">Offline search</h1>
        <button className="icon" onClick={onBack}>
          Back
        </button>
      </div>

      <input
        className="input"
        value={query}
        placeholder="Type the strip name"
        inputMode="search"
        autoComplete="off"
        onChange={(event) => {
          setQuery(event.target.value);
          void runSearch(event.target.value);
        }}
      />

      {error && <p className="error">{error}</p>}
      {searching && <p className="hint">Searching…</p>}
      {!searching && query.trim() && rows.length === 0 && (
        <p className="hint">Nothing matched. Check the spelling on the foil.</p>
      )}

      <ul className="list">
        {rows.map((medicine) => (
          <li key={`${medicine.brand_name}-${medicine.pack_size}`} className="card">
            <p className="value">{medicine.brand_name}</p>
            <p className="value small">{medicine.common_use_en}</p>
            <div className="row">
              <span className="price mono">{rupees(medicine.price_inr)}</span>
              <span className="value small">{medicine.pack_size}</span>
            </div>
            <p className="hint">{medicine.manufacturer}</p>
          </li>
        ))}
      </ul>
    </>
  );
}

/* ------------------------------------------------------- settings sheet */

function SettingsSheet({
  settings,
  stats,
  lastDebug,
  dbDownloading,
  dbProgress,
  dbDownloadError,
  onDownloadDatabase,
  onClose,
  onSaved,
  onOfflineSearch,
}: {
  settings: UserSettings;
  stats: DbStats | null;
  lastDebug: ScanResult | null;
  dbDownloading: boolean;
  dbProgress: DownloadProgress | null;
  dbDownloadError: string | null;
  onDownloadDatabase: () => void;
  onClose: () => void;
  onSaved: (next: UserSettings) => void;
  onOfflineSearch: () => void;
}) {
  const [active, setActive] = useState<ProviderId>(
    settings.active_provider === "opencode_zen" ? "opencode_zen" : "gemini"
  );
  const [geminiKey, setGeminiKey] = useState(settings.gemini_api_key ?? "");
  const [opencodeKey, setOpencodeKey] = useState(settings.opencode_api_key ?? "");
  const [geminiModel, setGeminiModel] = useState(settings.gemini_model ?? "");
  const [opencodeModel, setOpencodeModel] = useState(settings.opencode_model ?? "");
  const [baseUrl, setBaseUrl] = useState(
    settings.opencode_base_url ?? OPENCODE_DEFAULT_BASE_URL
  );
  const [reveal, setReveal] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [manifestUrl, setManifestUrl] = useState("");
  const [manifestEdit, setManifestEdit] = useState("");
  const [dbStatus, setDbStatus] = useState<DbUpdateStatus | null>(null);
  const [dbBusy, setDbBusy] = useState(false);
  const [appVersion, setAppVersion] = useState("");
  const [repo, setRepo] = useState("");
  const [repoEdit, setRepoEdit] = useState("");
  const [appStatus, setAppStatus] = useState<AppUpdateStatus | null>(null);
  const [appProgress, setAppProgress] = useState<AppUpdateProgress | null>(null);
  const [appBusy, setAppBusy] = useState(false);
  const [install, setInstall] = useState<InstallTriggerResult | null>(null);
  const [dbRepo, setDbRepo] = useState("");
  const [pat, setPat] = useState("");
  const [patReveal, setPatReveal] = useState(false);
  const [savedCount, setSavedCount] = useState(0);
  const [submissionNote, setSubmissionNote] = useState<string | null>(null);

  // A running download invalidates the last "update ready" answer.
  useEffect(() => {
    if (dbDownloading) setDbStatus(null);
  }, [dbDownloading]);

  useEffect(() => {
    void getDbManifestUrl().then((url) => {
      setManifestUrl(url);
      setManifestEdit(url);
    });
    void getAppRepo().then((value) => {
      setRepo(value);
      setRepoEdit(value);
    });
    void getAppVersion().then(setAppVersion);
    void getSubmissionSettings()
      .then((next) => {
        setDbRepo(next.db_repo);
        setPat(next.github_pat ?? "");
        setSavedCount(next.saved_count);
      })
      .catch(() => undefined);
  }, []);

  useEffect(() => {
    let active = true;
    // The database progress listener lives in App (single ownership).
    void onAppUpdateProgress((next) => {
      setAppProgress(next.stage === "done" ? null : next);
    }).then((stop) => {
      if (!active) stop();
    });
    return () => {
      active = false;
    };
  }, []);

  const checkDatabase = async () => {
    setDbBusy(true);
    setError(null);
    try {
      setDbStatus(await checkDbUpdate());
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setDbBusy(false);
    }
  };

  const checkApp = async () => {
    setAppBusy(true);
    setError(null);
    setInstall(null);
    try {
      setAppStatus(await checkAppUpdate());
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setAppBusy(false);
    }
  };

  const installApp = async () => {
    if (!appStatus?.apk_download_url) return;
    setAppBusy(true);
    setError(null);
    setAppProgress(null);
    try {
      setInstall(
        await downloadAndInstallAppUpdate(
          appStatus.apk_download_url,
          appStatus.sha256_url,
          appStatus.release_html_url
        )
      );
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setAppBusy(false);
      setAppProgress(null);
    }
  };

  const retryInstall = async () => {
    setAppBusy(true);
    setError(null);
    try {
      setInstall(await installDownloadedUpdate());
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setAppBusy(false);
    }
  };

  const saveSources = async () => {
    setDbBusy(true);
    try {
      const url = await setDbManifestUrl(manifestEdit);
      const resolvedRepo = await setAppRepo(repoEdit);
      setManifestUrl(url);
      setManifestEdit(url);
      setRepo(resolvedRepo);
      setRepoEdit(resolvedRepo);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setDbBusy(false);
    }
  };

  const saveSubmissionSettings = async () => {
    setError(null);
    setSubmissionNote(null);
    try {
      const next = await setSubmissionSettings(dbRepo, pat.trim() || null);
      setDbRepo(next.db_repo);
      setPat(next.github_pat ?? "");
      setSavedCount(next.saved_count);
      setSubmissionNote("Submission settings saved");
    } catch (cause) {
      setError(errorText(cause));
    }
  };

  const resetSources = async () => {
    setDbBusy(true);
    try {
      const url = await setDbManifestUrl("");
      const defaultRepo = await setAppRepo("");
      setManifestUrl(url);
      setManifestEdit(url);
      setRepo(defaultRepo);
      setRepoEdit(defaultRepo);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setDbBusy(false);
    }
  };

  const save = async () => {
    setSaving(true);
    setError(null);
    const next: UserSettings = {
      ...settings,
      gemini_api_key: geminiKey.trim() || null,
      opencode_api_key: opencodeKey.trim() || null,
      opencode_base_url: baseUrl.trim() || null,
      gemini_model: geminiModel.trim() || null,
      opencode_model: opencodeModel.trim() || null,
      active_provider: active,
    };
    try {
      await saveSettings(toSaveInput(next));
      onSaved(next);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setSaving(false);
    }
  };

  const presets = active === "gemini" ? GEMINI_MODEL_PRESETS : OPENCODE_MODEL_PRESETS;
  const model = active === "gemini" ? geminiModel : opencodeModel;
  const setModel = active === "gemini" ? setGeminiModel : setOpencodeModel;

  return (
    <div className="sheet-backdrop" role="dialog" aria-modal="true" aria-label="Settings">
      <div className="sheet">
        <div className="sheet-head">
          <h1 className="title">Settings</h1>
          <button className="icon" onClick={onClose}>
            Close
          </button>
        </div>

        <p className="label">Active provider</p>
        <div className="segmented">
          <button
            className="seg"
            aria-pressed={active === "gemini"}
            onClick={() => setActive("gemini")}
          >
            Gemini
          </button>
          <button
            className="seg"
            aria-pressed={active === "opencode_zen"}
            onClick={() => setActive("opencode_zen")}
          >
            OpenCode
          </button>
        </div>

        <div className="card">
          <div className="row">
            <p className="label">API key</p>
            <button className="icon tiny" onClick={() => setReveal(!reveal)}>
              {reveal ? "Hide" : "Show"}
            </button>
          </div>
          <input
            className="input"
            type={reveal ? "text" : "password"}
            value={active === "gemini" ? geminiKey : opencodeKey}
            autoComplete="off"
            spellCheck={false}
            placeholder="Paste key"
            onChange={(event) =>
              active === "gemini"
                ? setGeminiKey(event.target.value)
                : setOpencodeKey(event.target.value)
            }
          />
          <p className="hint">Stored on this phone only.</p>
        </div>

        <div className="card">
          <p className="label">Model ID</p>
          <div className="chips">
            {presets.map((preset) => (
              <button
                key={preset}
                className="chip"
                aria-pressed={model === preset}
                onClick={() => setModel(preset)}
              >
                {preset}
              </button>
            ))}
          </div>
          <input
            className="input"
            value={model}
            autoComplete="off"
            spellCheck={false}
            placeholder="Any vision model ID"
            onChange={(event) => setModel(event.target.value)}
          />
        </div>

        {active === "opencode_zen" && (
          <details className="card advanced">
            <summary>Advanced: Base URL</summary>
            <input
              className="input"
              value={baseUrl}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => setBaseUrl(event.target.value)}
            />
            <p className="hint">Default: {OPENCODE_DEFAULT_BASE_URL}</p>
          </details>
        )}

        {error && <p className="error">{error}</p>}

        <div className="sticky-action">
          <button className="primary" onClick={save} disabled={saving}>
            {saving ? "Saving…" : "Save Settings"}
          </button>
        </div>

        <h2 className="section-title">Updates</h2>

        <div className="card">
          <div className="row">
            <p className="label">Medicine database</p>
            <span
              className={`badge ${
                dbDownloading
                  ? "badge-new"
                  : dbStatus?.update_available
                    ? "badge-new"
                    : dbStatus
                      ? "badge-ok"
                      : ""
              }`}
            >
              {dbDownloading
                ? "Updating"
                : dbStatus?.update_available
                  ? "Update ready"
                  : dbStatus
                    ? "Up to date"
                    : "Offline"}
            </span>
          </div>
          <p className="value small">
            {stats
              ? `${stats.brands.toLocaleString("en-IN")} brands · ${stats.generics} generics`
              : dbDownloading
                ? "Downloading database…"
                : "No database installed yet"}
          </p>
          <p className="hint">
            Version {stats?.version ?? "—"}
            {dbStatus?.is_seed_only ? " · seed database" : ""}
          </p>

          {dbStatus?.update_available && (
            <>
              <p className="value small">New: {dbStatus.latest_version}</p>
              <p className="hint">
                {dbStatus.brand_count.toLocaleString("en-IN")} brands ·{" "}
                {megabytes(dbStatus.compressed_bytes)} download
              </p>
            </>
          )}
          {dbStatus && !dbStatus.update_available && (
            <p className="hint ok-text">Database is up to date.</p>
          )}

          {dbProgress && dbDownloading && (
            <>
              <div className="progress-track">
                <div className="progress-fill" style={{ width: `${dbProgress.percent}%` }} />
              </div>
              <p className="hint">
                {STAGE_TEXT[dbProgress.stage] ?? dbProgress.stage} {dbProgress.percent}%
              </p>
            </>
          )}

          {dbDownloadError && <p className="error">{dbDownloadError}</p>}

          {dbStatus?.update_available || !stats ? (
            <button
              className="primary"
              onClick={onDownloadDatabase}
              disabled={dbDownloading}
            >
              {dbDownloading
                ? "Updating…"
                : stats
                  ? "Update Database Now"
                  : "Download Database"}
            </button>
          ) : (
            <button
              className="secondary"
              onClick={checkDatabase}
              disabled={dbBusy || dbDownloading}
            >
              {dbBusy ? "Checking…" : "Check & Update Database"}
            </button>
          )}
          <button className="link" onClick={onOfflineSearch}>
            Open Offline Search
          </button>
        </div>

        <div className="card">
          <div className="row">
            <p className="label">App software</p>
            {appStatus && (
              <span className={`badge ${appStatus.update_available ? "badge-new" : "badge-ok"}`}>
                {appStatus.update_available ? "Update ready" : "Up to date"}
              </span>
            )}
          </div>
          <p className="value small">DawaLens{appVersion ? ` v${appVersion}` : ""}</p>

          {appStatus && !appStatus.update_available && (
            <p className="hint ok-text">App is up to date.</p>
          )}

          {appStatus?.update_available && (
            <>
              <p className="value small">
                New version v{appStatus.latest_version}
                {appStatus.apk_size_bytes ? ` · ${megabytes(appStatus.apk_size_bytes)}` : ""}
              </p>
              {appStatus.release_notes && (
                <p className="notes">{appStatus.release_notes}</p>
              )}
              {appProgress && appBusy && (
                <>
                  <div className="progress-track">
                    <div
                      className="progress-fill"
                      style={{ width: `${appProgress.percent}%` }}
                    />
                  </div>
                  <p className="hint">
                    {STAGE_TEXT[appProgress.stage] ?? appProgress.stage} {appProgress.percent}%
                  </p>
                </>
              )}
              <button className="primary" onClick={installApp} disabled={appBusy}>
                {appBusy ? "Working…" : "Download & Install Update"}
              </button>
            </>
          )}

          {install?.status === "permission_required" && (
            <div className="card warn">
              <p className="value small">
                Enable “Allow from this source” in Android Settings, then return and tap
                Install Update.
              </p>
              <button className="secondary" onClick={retryInstall} disabled={appBusy}>
                Install Downloaded Update
              </button>
            </div>
          )}
          {install?.status === "installer_launched" && (
            <p className="hint">Android installer opened. Follow the prompt to finish.</p>
          )}
          {install?.status === "open_browser" && (
            <p className="hint">Direct install is not possible here. Release page: {install.url}</p>
          )}

          {!appStatus && (
            <button className="secondary" onClick={checkApp} disabled={appBusy}>
              {appBusy ? "Checking…" : "Check for App Update"}
            </button>
          )}
          {appStatus && (
            <button className="link" onClick={checkApp} disabled={appBusy}>
              Check Again
            </button>
          )}
        </div>

        <details className="card advanced">
          <summary>Advanced: update sources</summary>
          <p className="label">Database manifest URL</p>
          <input
            className="input"
            value={manifestEdit}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => setManifestEdit(event.target.value)}
          />
          <p className="hint mono">{manifestUrl}</p>
          <p className="label">App GitHub repo (owner/repo)</p>
          <input
            className="input"
            value={repoEdit}
            autoComplete="off"
            spellCheck={false}
            placeholder="owner/repo"
            onChange={(event) => setRepoEdit(event.target.value)}
          />
          <p className="hint mono">{repo}</p>
          <div className="row-2">
            <button className="secondary" onClick={saveSources} disabled={dbBusy}>
              Save
            </button>
            <button className="secondary" onClick={resetSources} disabled={dbBusy}>
              Reset to Defaults
            </button>
          </div>
        </details>

        <details className="card advanced">
          <summary>Advanced: medicine submissions</summary>
          <p className="hint">
            Missing or misread strips can be sent to the database repo as a JSON file.
          </p>
          <p className="label">Submissions repo (owner/repo)</p>
          <input
            className="input"
            value={dbRepo}
            autoComplete="off"
            spellCheck={false}
            placeholder="owner/dawalens-db"
            onChange={(event) => setDbRepo(event.target.value)}
          />
          <div className="row">
            <p className="label">GitHub Fine-Grained Token (Optional, for 1-Tap PRs)</p>
            <button className="icon tiny" onClick={() => setPatReveal(!patReveal)}>
              {patReveal ? "Hide" : "Show"}
            </button>
          </div>
          <input
            className="input"
            type={patReveal ? "text" : "password"}
            value={pat}
            autoComplete="off"
            spellCheck={false}
            placeholder="github_pat_…"
            onChange={(event) => setPat(event.target.value)}
          />
          <p className="hint">
            Needs contents:write and pull_requests:write on this repo only. Leave blank to use
            Manual Export or GitHub Web PR instead.
          </p>
          <p className="hint">
            Saved local submissions: {savedCount} file{savedCount === 1 ? "" : "s"}
          </p>
          {submissionNote && <p className="hint ok-text">{submissionNote}</p>}
          <button className="secondary" onClick={saveSubmissionSettings}>
            Save Submission Settings
          </button>
        </details>

        <details className="card advanced">
          <summary>Last Scan Debug</summary>
          {lastDebug ? (
            <>
              <p className="hint mono">
                {lastDebug.provider_used} / {lastDebug.model_used} · fallback {lastDebug.fallback_attempts}
              </p>
              {"NotSure" in lastDebug.status && (
                <p className="hint mono">
                  Not Sure: {JSON.stringify(lastDebug.status.NotSure.reason)}
                </p>
              )}
              {lastDebug.diagnostics && (
                <>
                  <p className="label">Photo quality</p>
                  {lastDebug.diagnostics.photos.map((photo) => (
                    <p key={photo.index} className="hint mono">
                      Photo {photo.index + 1}: {photo.gate} · luma{" "}
                      {photo.metrics.mean_luma.toFixed(0)} · dark{" "}
                      {(photo.metrics.dark_pixel_ratio * 100).toFixed(0)}% · glare{" "}
                      {(photo.metrics.glare_pixel_ratio * 100).toFixed(0)}% · sharp{" "}
                      {photo.metrics.sharpness_score.toFixed(0)}
                      {photo.was_enhanced ? " · enhanced" : ""}
                    </p>
                  ))}
                  <p className="hint mono">
                    Gate {lastDebug.diagnostics.gate_ms} ms
                    {lastDebug.diagnostics.pre_api_rejected ? " · answered on device" : ""}
                  </p>
                </>
              )}
              <pre className="debug">
                {JSON.stringify(lastDebug.extracted, null, 2)}
              </pre>
              <p className="label">Top DB scores</p>
              {lastDebug.top_scores.length === 0 ? (
                <p className="hint">No candidates shortlisted.</p>
              ) : (
                <ul className="list">
                  {lastDebug.top_scores.map((score) => (
                    <li key={score.brand_name} className="value small">
                      {score.brand_name} — {score.score.toFixed(3)}
                    </li>
                  ))}
                </ul>
              )}
            </>
          ) : (
            <p className="hint">No scan yet on this device.</p>
          )}
        </details>
      </div>
    </div>
  );
}
