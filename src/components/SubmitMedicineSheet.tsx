/**
 * Bottom sheet that turns a scanned strip (missing, blurry or misread) into a
 * `dawalens-db` submission: JSON file, CSV row, text snippet, manual GitHub
 * Web upload, or a one-tap pull request when a PAT is configured.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  createSubmissionPr,
  draftSubmissionFromScan,
  exportSubmissionFiles,
  getSubmissionSettings,
  openExternalUrl,
  previewSubmissionArtifacts,
} from "../lib/tauriApi";
import type {
  CreatedPrResult,
  ExportedSubmission,
  StripExtraction,
  SubmissionArtifacts,
  SubmissionDraft,
} from "../types/ipc";

const RELEASE_TYPES = ["IR", "SR", "ER", "XR", "CR", "DT", "MD"] as const;

const CATEGORIES = [
  "Fever / Pain",
  "Blood Pressure (BP)",
  "Sugar (Diabetes)",
  "Acidity / Gas",
  "Cholesterol",
  "Thyroid",
  "Allergy / Cold",
  "Antibiotic (Infection)",
  "Vitamin / Supplement",
  "Heart / Blood Thinner",
  "General Medicine",
] as const;

const SOURCE_NOTE = "submitted_from_dawalens_mobile";

type SaveFormat = "json" | "txt";

function errorText(cause: unknown): string {
  const message = cause instanceof Error ? cause.message : String(cause);
  return message.replace(/^Error:\s*/i, "");
}

/** `data:image/jpeg;base64,xxx` -> `xxx` (the IPC wants raw base64). */
function rawBase64(dataUrl: string): string {
  const index = dataUrl.indexOf("base64,");
  return index >= 0 ? dataUrl.slice(index + 7) : dataUrl;
}

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    /* fall through to the selection fallback */
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
}

export function SubmitMedicineSheet({
  photo,
  extraction,
  onClose,
  onToast,
}: {
  photo: string;
  extraction: StripExtraction | null;
  onClose: () => void;
  onToast: (message: string) => void;
}) {
  const [hasToken, setHasToken] = useState(false);
  const [brand, setBrand] = useState("");
  const [composition, setComposition] = useState("");
  const [release, setRelease] = useState("IR");
  const [category, setCategory] = useState<string>("Fever / Pain");
  const [useText, setUseText] = useState("");
  const [manufacturer, setManufacturer] = useState("");
  const [packSize, setPackSize] = useState("");
  const [price, setPrice] = useState("");
  const [moreOpen, setMoreOpen] = useState(false);

  const [previewOpen, setPreviewOpen] = useState(false);
  const [previewTab, setPreviewTab] = useState<"json" | "csv">("json");
  const [artifacts, setArtifacts] = useState<SubmissionArtifacts | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);

  const [reading, setReading] = useState(false);
  const [busy, setBusy] = useState<"save" | "pr" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState<ExportedSubmission | null>(null);
  const [pr, setPr] = useState<CreatedPrResult | null>(null);
  const [format, setFormat] = useState<SaveFormat>("json");

  const prefilled = useRef(false);

  const applyDraft = useCallback((draft: SubmissionDraft) => {
    setBrand(draft.brand_name ?? "");
    setComposition(draft.raw_composition ?? "");
    if (draft.release_type) setRelease(draft.release_type);
    if (draft.plain_category) setCategory(draft.plain_category);
    setUseText(draft.common_use_en ?? "");
    setManufacturer(draft.manufacturer ?? "");
    setPackSize(draft.pack_size ?? "");
    setPrice(draft.price_inr != null ? String(draft.price_inr) : "");
  }, []);

  // Pre-fill instantly from the scan that failed; no network call.
  useEffect(() => {
    if (prefilled.current) return;
    prefilled.current = true;
    void (async () => {
      try {
        applyDraft(await draftSubmissionFromScan([], extraction));
      } catch {
        /* the form stays empty and manual entry still works */
      }
    })();
    void getSubmissionSettings()
      .then((next) => setHasToken(Boolean(next.github_pat)))
      .catch(() => setHasToken(false));
  }, [applyDraft, extraction]);

  const toDraft = useCallback((): SubmissionDraft => {
    const priceValue = Number(price);
    return {
      brand_name: brand.trim(),
      raw_composition: composition.trim(),
      release_type: release,
      dosage_form: "tablet",
      manufacturer: manufacturer.trim() || null,
      pack_size: packSize.trim() || null,
      price_inr: Number.isFinite(priceValue) && price.trim() !== "" ? priceValue : null,
      plain_category: category,
      common_use_en: useText.trim(),
      source_note: SOURCE_NOTE,
      original_extraction: extraction ?? null,
      submitted_at: null,
      vision_assisted: false,
    };
  }, [brand, category, composition, extraction, manufacturer, packSize, price, release, useText]);

  const canBuild = brand.trim().length > 0 && composition.trim().length > 0;

  // Live preview: debounced, and only while the tab is open.
  useEffect(() => {
    if (!previewOpen || !canBuild) return;
    const timer = window.setTimeout(() => {
      void (async () => {
        try {
          setArtifacts(await previewSubmissionArtifacts(toDraft()));
          setPreviewError(null);
        } catch (cause) {
          setArtifacts(null);
          setPreviewError(errorText(cause));
        }
      })();
    }, 350);
    return () => window.clearTimeout(timer);
  }, [canBuild, previewOpen, toDraft]);

  /** Always rebuilt from the current form, so copy/open never sends stale text. */
  const ensureArtifacts = useCallback(async (): Promise<SubmissionArtifacts> => {
    const next = await previewSubmissionArtifacts(toDraft());
    setArtifacts(next);
    return next;
  }, [toDraft]);

  const readPhoto = async () => {
    if (!photo) {
      setError("No photo on this scan. Type the details instead.");
      return;
    }
    setReading(true);
    setError(null);
    try {
      const draft = await draftSubmissionFromScan([rawBase64(photo)], null);
      applyDraft(draft);
      if (!draft.brand_name && !draft.raw_composition) {
        setError("The photo is too unclear. Type the brand and salt from the foil.");
      }
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setReading(false);
    }
  };

  const save = async () => {
    setBusy("save");
    setError(null);
    try {
      const result = await exportSubmissionFiles(
        toDraft(),
        format,
        photo ? rawBase64(photo) : null
      );
      setSaved(result);
      onToast(`Saved ${result.filename}`);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const copy = async (text: string, label: string) => {
    const ok = await copyText(text);
    onToast(ok ? `${label} copied` : "Could not copy. Save the file instead.");
  };

  const copyJson = async () => {
    try {
      const built = await ensureArtifacts();
      await copy(built.json_content, "JSON");
    } catch (cause) {
      setError(errorText(cause));
    }
  };

  const copyCsv = async () => {
    try {
      const built = await ensureArtifacts();
      await copy(built.csv_row, "CSV row");
    } catch (cause) {
      setError(errorText(cause));
    }
  };

  const openGitHubWeb = async () => {
    setError(null);
    try {
      const built = await ensureArtifacts();
      await openExternalUrl(built.github_new_file_url);
      if (!built.github_url_embedded) {
        onToast("File is large: copy the JSON, then paste it on the GitHub page.");
      }
    } catch (cause) {
      setError(errorText(cause));
    }
  };

  const submitPr = async () => {
    setBusy("pr");
    setError(null);
    try {
      setPr(await createSubmissionPr(toDraft()));
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const preview = useMemo(() => {
    if (!artifacts) return "";
    return previewTab === "json"
      ? artifacts.json_content
      : `${artifacts.header_row}\n${artifacts.csv_row}`;
  }, [artifacts, previewTab]);

  return (
    <div className="sheet-backdrop" role="dialog" aria-modal="true" aria-label="Submit medicine">
      <div className="sheet">
        <div className="sheet-head">
          <h1 className="title">Submit medicine</h1>
          <button className="icon" onClick={onClose}>
            Close
          </button>
        </div>

        <p className="hint">
          Helps the next person who scans this strip. Only text is shared — the photo stays
          on this phone.
        </p>

        {photo && <img className="thumb" src={photo} alt="Scanned strip" />}

        {photo && (
          <button className="secondary" onClick={readPhoto} disabled={reading}>
            {reading ? "Reading photo…" : "Auto-Read Photo for Form"}
          </button>
        )}

        <div className="card">
          <p className="label">Brand name (required)</p>
          <input
            className="input"
            value={brand}
            autoComplete="off"
            placeholder="e.g. Sumo Tablet"
            onChange={(event) => setBrand(event.target.value)}
          />

          <p className="label">Active salt &amp; strength (required)</p>
          <input
            className="input"
            value={composition}
            autoComplete="off"
            placeholder="e.g. Nimesulide 100mg + Paracetamol 325mg"
            onChange={(event) => setComposition(event.target.value)}
          />

          <p className="label">Release type</p>
          <select
            className="input"
            value={release}
            onChange={(event) => setRelease(event.target.value)}
          >
            {RELEASE_TYPES.map((value) => (
              <option key={value} value={value}>
                {value}
              </option>
            ))}
          </select>

          <p className="label">Category</p>
          <select
            className="input"
            value={category}
            onChange={(event) => setCategory(event.target.value)}
          >
            {CATEGORIES.map((value) => (
              <option key={value} value={value}>
                {value}
              </option>
            ))}
          </select>

          <p className="label">What it is used for</p>
          <input
            className="input"
            value={useText}
            autoComplete="off"
            placeholder="e.g. Relieves fever and body pain"
            onChange={(event) => setUseText(event.target.value)}
          />
        </div>

        <details
          className="card advanced"
          open={moreOpen}
          onToggle={(event) => setMoreOpen(event.currentTarget.open)}
        >
          <summary>More details (optional)</summary>
          <p className="label">Manufacturer</p>
          <input
            className="input"
            value={manufacturer}
            autoComplete="off"
            onChange={(event) => setManufacturer(event.target.value)}
          />
          <p className="label">Pack size</p>
          <input
            className="input"
            value={packSize}
            autoComplete="off"
            placeholder="e.g. 15 tablets"
            onChange={(event) => setPackSize(event.target.value)}
          />
          <p className="label">Price (₹)</p>
          <input
            className="input"
            type="number"
            inputMode="decimal"
            min="0"
            step="0.01"
            value={price}
            onChange={(event) => setPrice(event.target.value)}
          />
        </details>

        <details
          className="card advanced"
          open={previewOpen}
          onToggle={(event) => setPreviewOpen(event.currentTarget.open)}
        >
          <summary>Preview the uploaded file</summary>
          {!canBuild && <p className="hint">Fill brand and salt to see the file.</p>}
          {canBuild && (
            <>
              <div className="segmented">
                <button
                  className="seg"
                  aria-pressed={previewTab === "json"}
                  onClick={() => setPreviewTab("json")}
                >
                  JSON
                </button>
                <button
                  className="seg"
                  aria-pressed={previewTab === "csv"}
                  onClick={() => setPreviewTab("csv")}
                >
                  CSV / Text
                </button>
              </div>
              {previewError && <p className="error">{previewError}</p>}
              {preview && <pre className="debug preview">{preview}</pre>}
              {artifacts && (
                <p className="hint mono">
                  {artifacts.repo_path} · salt {artifacts.submission.canonical_salt_key}
                </p>
              )}
            </>
          )}
        </details>

        {error && <p className="error">{error}</p>}

        {pr && (
          <div className="card ok">
            <p className="value">Pull request #{pr.pr_number} opened</p>
            <p className="hint mono">{pr.file_path}</p>
            <button className="secondary" onClick={() => void openExternalUrl(pr.pr_url)}>
              Open PR in Browser
            </button>
            <button className="link" onClick={() => void copy(pr.pr_url, "PR link")}>
              Copy PR Link
            </button>
          </div>
        )}

        {saved && (
          <div className="card ok">
            <p className="value small">Saved {saved.filename}</p>
            <p className="hint mono">{saved.file_path}</p>
            <p className="hint">
              Use “Upload via GitHub Web” below to put it in the database repository.
            </p>
          </div>
        )}

        <div className="sticky-action">
          {hasToken && (
            <button className="primary" onClick={submitPr} disabled={!canBuild || busy !== null}>
              {busy === "pr" ? "Creating PR…" : "Create GitHub PR"}
            </button>
          )}

          <div className="segmented">
            <button
              className="seg"
              aria-pressed={format === "json"}
              onClick={() => setFormat("json")}
            >
              JSON
            </button>
            <button
              className="seg"
              aria-pressed={format === "txt"}
              onClick={() => setFormat("txt")}
            >
              TXT
            </button>
          </div>
          <button className="secondary" onClick={save} disabled={!canBuild || busy !== null}>
            {busy === "save" ? "Saving…" : `Save ${format.toUpperCase()} File`}
          </button>

          <div className="row-2">
            <button className="secondary" onClick={copyJson} disabled={!canBuild}>
              Copy JSON
            </button>
            <button className="secondary" onClick={copyCsv} disabled={!canBuild}>
              Copy CSV Row
            </button>
          </div>

          <button className="link" onClick={openGitHubWeb} disabled={!canBuild}>
            Upload via GitHub Web (No Token)
          </button>
        </div>
      </div>
    </div>
  );
}
