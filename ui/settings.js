document.addEventListener("DOMContentLoaded", async () => {
  const form = document.getElementById("settings-form");
  const fieldsContainer = document.getElementById("settings-fields");
  const applyButton = document.getElementById("apply-button");
  const retryButton = document.getElementById("retry-button");
  const statusMessage = document.getElementById("status-message");
  const errorMessage = document.getElementById("error-message");

  const fields = {
    width: { input: document.getElementById("width"), error: document.getElementById("width-error") },
    height: { input: document.getElementById("height"), error: document.getElementById("height-error") },
    fontSize: { input: document.getElementById("font-size"), error: document.getElementById("font-size-error") },
    lyricOffsetMilliseconds: { input: document.getElementById("lyric-offset"), error: document.getElementById("lyric-offset-error") },
    themeMode: { input: document.getElementById("theme-mode"), error: null },
    textAlign: { input: document.getElementById("text-align"), error: null },
    showAlbumArt: { input: document.getElementById("show-album-art"), error: null },
    showSurroundingLyrics: { input: document.getElementById("show-surrounding-lyrics"), error: null },
    marqueeLongLyrics: { input: document.getElementById("marquee-long-lyrics"), error: null },
    wrapLongLyrics: { input: document.getElementById("wrap-long-lyrics"), error: null },
    autoHideWhenIdle: { input: document.getElementById("auto-hide-when-idle"), error: null },
    hideInFullscreen: { input: document.getElementById("hide-in-fullscreen"), error: null },
    clickThroughWhenLocked: { input: document.getElementById("click-through-when-locked"), error: null },
    alwaysOnTop: { input: document.getElementById("always-on-top"), error: null },
    runOnStartup: { input: document.getElementById("run-on-startup"), error: null },
    preferredMediaApps: { input: document.getElementById("preferred-media-apps"), error: null },
    ignoredMediaApps: { input: document.getElementById("ignored-media-apps"), error: null },
  };
  const fieldNames = Object.keys(fields);
  const booleanFields = new Set([
    "showAlbumArt",
    "showSurroundingLyrics",
    "marqueeLongLyrics",
    "wrapLongLyrics",
    "autoHideWhenIdle",
    "hideInFullscreen",
    "clickThroughWhenLocked",
    "alwaysOnTop",
    "runOnStartup",
  ]);
  const stringFields = new Set(["themeMode", "textAlign"]);
  const listFields = new Set(["preferredMediaApps", "ignoredMediaApps"]);
  const numericBounds = {
    width: { min: 400, max: 2147483647 },
    height: { min: 42, max: 2147483647 },
    fontSize: { min: 1, max: 2147483647 },
    lyricOffsetMilliseconds: { min: -2147483648, max: 2147483647 },
  };

  let savedValues = null;
  let ready = false;
  let saving = false;
  let loadSequence = 0;
  const touchedFields = new Set();

  function setStatus(message) {
    statusMessage.textContent = message;
  }

  function setError(message) {
    errorMessage.textContent = message;
    errorMessage.hidden = !message;
  }

  function errorText(error) {
    if (typeof error === "string") return error;
    if (error instanceof Error) return error.message;
    return String(error);
  }

  function parseAppList(raw) {
    if (Array.isArray(raw)) {
      return raw.map((item) => String(item).trim()).filter(Boolean);
    }
    return String(raw || "")
      .split(",")
      .map((item) => item.trim())
      .filter(Boolean);
  }

  function readField(name) {
    const input = fields[name].input;
    if (input.type === "checkbox") return input.checked;
    if (listFields.has(name)) return parseAppList(input.value);
    if (stringFields.has(name)) return input.value;
    if (!input.value.trim() || !Number.isInteger(input.valueAsNumber)) return null;
    return input.valueAsNumber;
  }

  function writeField(name, value) {
    const input = fields[name].input;
    if (input.type === "checkbox") {
      input.checked = value;
    } else if (listFields.has(name)) {
      input.value = Array.isArray(value) ? value.join(", ") : "";
    } else {
      input.value = String(value);
    }
  }

  function normalizeConfig(config) {
    const normalized = {
      width: config?.width,
      height: config?.height,
      fontSize: config?.fontSize,
      lyricOffsetMilliseconds: config?.lyricOffsetMilliseconds,
      themeMode: config?.themeMode ?? "auto",
      textAlign: config?.textAlign ?? "left",
      showAlbumArt: config?.showAlbumArt ?? true,
      showSurroundingLyrics: config?.showSurroundingLyrics ?? true,
      marqueeLongLyrics: config?.marqueeLongLyrics ?? true,
      wrapLongLyrics: config?.wrapLongLyrics,
      autoHideWhenIdle: config?.autoHideWhenIdle ?? false,
      hideInFullscreen: config?.hideInFullscreen ?? true,
      clickThroughWhenLocked: config?.clickThroughWhenLocked ?? false,
      alwaysOnTop: config?.alwaysOnTop,
      runOnStartup: config?.runOnStartup ?? false,
      preferredMediaApps: parseAppList(config?.preferredMediaApps ?? []),
      ignoredMediaApps: parseAppList(config?.ignoredMediaApps ?? []),
    };

    for (const name of fieldNames) {
      const value = normalized[name];
      if (booleanFields.has(name)) {
        if (typeof value !== "boolean") throw new Error("Taskbar Lyrics returned incomplete settings.");
      } else if (stringFields.has(name)) {
        if (typeof value !== "string") throw new Error("Taskbar Lyrics returned incomplete settings.");
      } else if (listFields.has(name)) {
        if (!Array.isArray(value)) throw new Error("Taskbar Lyrics returned incomplete settings.");
      } else {
        if (typeof value !== "number" || !Number.isInteger(value)) {
          throw new Error("Taskbar Lyrics returned invalid numeric settings.");
        }
      }
    }
    return normalized;
  }

  function getFieldError(name) {
    const { input } = fields[name];
    if (input.type === "checkbox" || stringFields.has(name) || listFields.has(name)) return "";
    const value = readField(name);

    if (!input.value.trim()) return "Enter a value.";
    if (value === null) return "Enter a whole number.";

    const bounds = numericBounds[name];
    if (value < bounds.min) return `Enter ${bounds.min} or more.`;
    if (value > bounds.max) return `Enter ${bounds.max} or less.`;
    return "";
  }

  function updateFieldError(name, shouldShow) {
    const field = fields[name];
    if (!field.error) return false;

    const message = getFieldError(name);
    const visible = shouldShow && Boolean(message);
    field.error.textContent = visible ? message : "";
    field.error.hidden = !visible;
    field.input.setAttribute("aria-invalid", String(visible));
    return Boolean(message);
  }

  function isDirty(name) {
    const value = readField(name);
    if (listFields.has(name)) {
      const prev = savedValues[name] || [];
      return value.length !== prev.length || value.some((v, idx) => v !== prev[idx]);
    }
    return value === null || value !== savedValues[name];
  }

  function collectUpdate(showErrors = false) {
    const update = {};
    let hasInvalidChangedField = false;

    for (const name of fieldNames) {
      const dirty = isDirty(name);
      const shouldShowError = showErrors || touchedFields.has(name);
      const invalid = updateFieldError(name, shouldShowError);
      if (!dirty) continue;
      if (invalid) {
        hasInvalidChangedField = true;
        continue;
      }
      update[name] = readField(name);
    }

    return { update, hasInvalidChangedField };
  }

  function renderFormState() {
    if (!savedValues) {
      applyButton.disabled = true;
      return;
    }
    const { update, hasInvalidChangedField } = collectUpdate();
    applyButton.disabled = !ready || saving || hasInvalidChangedField || Object.keys(update).length === 0;
  }

  const trackOffsetsList = document.getElementById("track-offsets-list");
  const clearTrackOffsetsBtn = document.getElementById("clear-track-offsets-btn");

  function formatTrackKeyLabel(key) {
    const parts = String(key || "").split(":::");
    const title = (parts[0] || "").trim();
    const artist = (parts[1] || "").trim();
    const toTitleCase = (str) =>
      str.replace(/\b\w/g, (ch) => ch.toUpperCase());
    if (title && artist) return `${toTitleCase(title)} — ${toTitleCase(artist)}`;
    return toTitleCase(title || artist || key);
  }

  function renderTrackOffsets(offsetsMap) {
    if (!trackOffsetsList) return;
    const entries = Object.entries(offsetsMap || {})
      .filter(([, value]) => typeof value === "number" && value !== 0)
      .sort(([a], [b]) => a.localeCompare(b));

    if (clearTrackOffsetsBtn) {
      clearTrackOffsetsBtn.hidden = entries.length === 0;
    }

    trackOffsetsList.textContent = "";
    if (entries.length === 0) {
      const empty = document.createElement("p");
      empty.className = "track-offsets-empty";
      empty.textContent =
        "No custom song offsets saved yet. Use right-click → Lyric Sync or Alt + Scroll on the overlay to adjust a song.";
      trackOffsetsList.appendChild(empty);
      return;
    }

    for (const [trackKey, offsetMs] of entries) {
      const row = document.createElement("div");
      row.className = "track-offset-row";

      const label = document.createElement("span");
      label.className = "track-offset-label";
      label.textContent = formatTrackKeyLabel(trackKey);
      label.title = label.textContent;

      const controls = document.createElement("div");
      controls.className = "track-offset-controls";

      const input = document.createElement("input");
      input.type = "number";
      input.className = "track-offset-input";
      input.min = "-30000";
      input.max = "30000";
      input.step = "50";
      input.value = String(offsetMs);
      input.setAttribute("aria-label", `Offset in milliseconds for ${label.textContent}`);

      const unit = document.createElement("span");
      unit.className = "unit";
      unit.textContent = "ms";

      const saveBtn = document.createElement("button");
      saveBtn.type = "button";
      saveBtn.className = "secondary-button";
      saveBtn.textContent = "Save";
      saveBtn.disabled = true;

      const updateSaveBtn = () => {
        const parsed = input.valueAsNumber;
        const valid = input.value.trim() !== "" && Number.isInteger(parsed) && parsed >= -30000 && parsed <= 30000;
        saveBtn.disabled = !valid || parsed === offsetMs;
      };
      input.addEventListener("input", updateSaveBtn);
      input.addEventListener("keydown", (event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          if (!saveBtn.disabled) saveBtn.click();
        }
      });

      saveBtn.addEventListener("click", async () => {
        const parsed = input.valueAsNumber;
        if (!Number.isInteger(parsed)) return;
        setError("");
        try {
          const updated = await window.__TAURI__.core.invoke("set_track_offset", {
            trackKey,
            offsetMs: parsed,
          });
          renderTrackOffsets(updated?.trackOffsets);
          setStatus(parsed === 0 ? "Custom song offset removed." : "Custom song offset saved.");
        } catch (error) {
          setError(`Failed to save song offset: ${errorText(error)}`);
        }
      });

      const removeBtn = document.createElement("button");
      removeBtn.type = "button";
      removeBtn.className = "secondary-button";
      removeBtn.textContent = "Remove";
      removeBtn.addEventListener("click", async () => {
        setError("");
        try {
          const updated = await window.__TAURI__.core.invoke("set_track_offset", {
            trackKey,
            offsetMs: 0,
          });
          renderTrackOffsets(updated?.trackOffsets);
          setStatus("Custom song offset removed.");
        } catch (error) {
          setError(`Failed to remove song offset: ${errorText(error)}`);
        }
      });

      controls.appendChild(input);
      controls.appendChild(unit);
      controls.appendChild(saveBtn);
      controls.appendChild(removeBtn);

      row.appendChild(label);
      row.appendChild(controls);
      trackOffsetsList.appendChild(row);
    }
  }

  if (clearTrackOffsetsBtn) {
    clearTrackOffsetsBtn.addEventListener("click", async () => {
      if (!ready || saving) return;
      setError("");
      try {
        const updated = await window.__TAURI__.core.invoke("clear_all_track_offsets");
        renderTrackOffsets(updated?.trackOffsets);
        setStatus("All custom song offsets cleared.");
      } catch (error) {
        setError(`Failed to clear song offsets: ${errorText(error)}`);
      }
    });
  }

  function setFormValues(config) {
    savedValues = normalizeConfig(config);
    for (const name of fieldNames) writeField(name, savedValues[name]);
    renderTrackOffsets(config?.trackOffsets);
    touchedFields.clear();
    ready = true;
    fieldsContainer.disabled = false;
    setStatus("");
    setError("");
    renderFormState();
  }

  async function loadConfig() {
    const sequence = ++loadSequence;
    ready = false;
    fieldsContainer.disabled = true;
    retryButton.hidden = true;
    applyButton.disabled = true;
    setStatus("Loading settings…");
    setError("");

    try {
      const config = await window.__TAURI__.core.invoke("get_config");
      if (sequence !== loadSequence) return;
      setFormValues(config);
    } catch (error) {
      if (sequence !== loadSequence) return;
      savedValues = null;
      ready = false;
      setStatus("");
      setError(`Settings could not be loaded: ${errorText(error)}`);
      retryButton.hidden = false;
    }
  }

  function mergeExternalConfig(config) {
    if (!ready || !config || typeof config !== "object") return;
    let nextValues;
    try {
      nextValues = normalizeConfig({ ...savedValues, ...config });
    } catch {
      return;
    }

    const dirtyBeforeUpdate = new Set(fieldNames.filter(isDirty));
    savedValues = nextValues;
    for (const name of fieldNames) {
      if (!dirtyBeforeUpdate.has(name)) writeField(name, savedValues[name]);
    }
    if (config.trackOffsets && typeof config.trackOffsets === "object") {
      renderTrackOffsets(config.trackOffsets);
    }
    renderFormState();
  }

  for (const name of fieldNames) {
    const input = fields[name].input;
    input.addEventListener("input", () => {
      if (touchedFields.has(name)) updateFieldError(name, true);
      setError("");
      setStatus("");
      renderFormState();
    });
    input.addEventListener("change", () => {
      setError("");
      renderFormState();
    });
    input.addEventListener("blur", () => {
      touchedFields.add(name);
      updateFieldError(name, true);
      renderFormState();
    });
  }

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (!ready || saving) return;

    const { update, hasInvalidChangedField } = collectUpdate(true);
    if (hasInvalidChangedField || Object.keys(update).length === 0) {
      renderFormState();
      return;
    }

    saving = true;
    fieldsContainer.disabled = true;
    applyButton.textContent = "Applying…";
    setError("");
    setStatus("Applying settings…");
    renderFormState();

    try {
      const config = await window.__TAURI__.core.invoke("apply_settings", { update });
      setFormValues(config);
      setStatus("Settings applied.");
    } catch (error) {
      setError(`Settings could not be saved: ${errorText(error)} Try Apply again.`);
    } finally {
      saving = false;
      fieldsContainer.disabled = !ready;
      applyButton.textContent = "Apply";
      renderFormState();
    }
  });

  retryButton.addEventListener("click", loadConfig);

  // Troubleshooting Actions
  const switchLyricsBtn = document.getElementById("switch-lyrics-btn");
  const resetPositionBtn = document.getElementById("reset-position-btn");
  const clearCacheBtn = document.getElementById("clear-cache-btn");
  const lyricsVersionModal = document.getElementById("lyrics-version-modal");
  const lyricsVersionSubtitle = document.getElementById("lyrics-version-subtitle");
  const lyricsVersionBody = document.getElementById("lyrics-version-body");
  const closeLyricsVersionBtn = document.getElementById("close-lyrics-version-btn");
  const dismissLyricsVersionBtn = document.getElementById("dismiss-lyrics-version-btn");
  const resetLyricsVersionBtn = document.getElementById("reset-lyrics-version-btn");

  let activeVersionTrackKey = "";

  function formatDuration(secs) {
    if (!secs || secs <= 0) return "--:--";
    const m = Math.floor(secs / 60);
    const s = secs % 60;
    return `${m}:${String(s).padStart(2, "0")}`;
  }

  async function applyLyricsVersionChoice(lrclibId) {
    if (!activeVersionTrackKey) return;
    lyricsVersionBody.textContent = "";
    const loading = document.createElement("p");
    loading.className = "version-status-text";
    loading.textContent = "Loading selected lyrics…";
    lyricsVersionBody.appendChild(loading);
    if (resetLyricsVersionBtn) resetLyricsVersionBtn.disabled = true;

    try {
      await window.__TAURI__.core.invoke("select_lyrics_version", {
        trackKey: activeVersionTrackKey,
        lrclibId,
      });
      setStatus(lrclibId === null ? "Lyrics reset to automatic match." : "Switched lyrics version.");
      lyricsVersionModal?.close();
    } catch (error) {
      lyricsVersionBody.textContent = "";
      const errEl = document.createElement("p");
      errEl.className = "error-message";
      errEl.textContent = `Could not switch lyrics: ${errorText(error)}`;
      lyricsVersionBody.appendChild(errEl);
    } finally {
      if (resetLyricsVersionBtn) resetLyricsVersionBtn.disabled = false;
    }
  }

  async function openLyricsVersionModal() {
    if (!lyricsVersionModal || !lyricsVersionBody) return;
    activeVersionTrackKey = "";
    if (lyricsVersionSubtitle) {
      lyricsVersionSubtitle.textContent = "Searching LRCLIB matches for the active track…";
    }
    if (resetLyricsVersionBtn) resetLyricsVersionBtn.hidden = true;
    lyricsVersionBody.textContent = "";
    const loading = document.createElement("p");
    loading.className = "version-status-text";
    loading.textContent = "Loading versions…";
    lyricsVersionBody.appendChild(loading);
    if (!lyricsVersionModal.open) {
      lyricsVersionModal.showModal();
    }

    try {
      const response = await window.__TAURI__.core.invoke("search_lyrics_versions");
      activeVersionTrackKey = response.trackKey || "";
      if (lyricsVersionSubtitle) {
        lyricsVersionSubtitle.textContent = response.trackLabel || "Active track";
      }
      if (resetLyricsVersionBtn) {
        resetLyricsVersionBtn.hidden = response.selectedId === null || response.selectedId === undefined;
      }

      lyricsVersionBody.textContent = "";
      const candidates = Array.isArray(response.candidates) ? response.candidates : [];
      if (candidates.length === 0) {
        const empty = document.createElement("p");
        empty.className = "version-status-text";
        empty.textContent = "No synchronized lyrics versions were found on LRCLIB for this track.";
        lyricsVersionBody.appendChild(empty);
        return;
      }

      const list = document.createElement("div");
      list.className = "version-candidate-list";
      for (const item of candidates) {
        const row = document.createElement("div");
        const isSelected = response.selectedId === item.id;
        row.className = isSelected ? "version-candidate-item is-selected" : "version-candidate-item";

        const info = document.createElement("div");
        info.className = "version-candidate-info";

        const title = document.createElement("strong");
        title.textContent = `${item.trackName} — ${item.artistName}`;
        info.appendChild(title);

        const meta = document.createElement("span");
        meta.className = "field-help";
        const parts = [];
        if (item.albumName) parts.push(item.albumName);
        parts.push(formatDuration(item.durationSecs));
        parts.push(`${item.lineCount} lines`);
        meta.textContent = parts.join(" • ");
        info.appendChild(meta);

        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = isSelected ? "apply-button" : "secondary-button";
        btn.textContent = isSelected ? "Selected" : "Use";
        btn.disabled = isSelected;
        btn.addEventListener("click", () => applyLyricsVersionChoice(item.id));

        row.appendChild(info);
        row.appendChild(btn);
        list.appendChild(row);
      }
      lyricsVersionBody.appendChild(list);
    } catch (error) {
      lyricsVersionBody.textContent = "";
      const errEl = document.createElement("p");
      errEl.className = "version-status-text";
      errEl.textContent = errorText(error);
      lyricsVersionBody.appendChild(errEl);
    }
  }

  if (switchLyricsBtn) {
    switchLyricsBtn.addEventListener("click", openLyricsVersionModal);
  }
  if (lyricsVersionModal) {
    const closeVersionModal = () => lyricsVersionModal.close();
    if (closeLyricsVersionBtn) closeLyricsVersionBtn.addEventListener("click", closeVersionModal);
    if (dismissLyricsVersionBtn) dismissLyricsVersionBtn.addEventListener("click", closeVersionModal);
    if (resetLyricsVersionBtn) {
      resetLyricsVersionBtn.addEventListener("click", () => applyLyricsVersionChoice(null));
    }
    lyricsVersionModal.addEventListener("click", (event) => {
      if (event.target === lyricsVersionModal) {
        lyricsVersionModal.close();
      }
    });
  }

  if (resetPositionBtn) {
    resetPositionBtn.addEventListener("click", async () => {
      if (!ready || saving) return;
      setError("");
      setStatus("Resetting position…");
      try {
        await window.__TAURI__.core.invoke("reset_position");
        setStatus("Overlay position reset to default.");
      } catch (error) {
        setError(`Failed to reset position: ${errorText(error)}`);
      }
    });
  }

  if (clearCacheBtn) {
    clearCacheBtn.addEventListener("click", async () => {
      if (!ready || saving) return;
      setError("");
      setStatus("Clearing cache…");
      try {
        await window.__TAURI__.core.invoke("clear_cache");
        setStatus("Cache cleared successfully.");
      } catch (error) {
        setError(`Failed to clear cache: ${errorText(error)}`);
      }
    });
  }

  // About & Release Notes Modal Logic
  const appVersionEl = document.getElementById("app-version");
  const openChangelogBtn = document.getElementById("open-changelog-btn");
  const openGithubBtn = document.getElementById("open-github-btn");
  const changelogModal = document.getElementById("changelog-modal");
  const closeChangelogBtn = document.getElementById("close-changelog-btn");
  const dismissChangelogBtn = document.getElementById("dismiss-changelog-btn");
  const changelogBody = document.getElementById("changelog-body");

  let repoUrl = "https://github.com/fachryafrz/taskbar-lyrics";

  const releaseNotes = [
    {
      version: "0.3.0",
      date: "December 2026",
      tag: "Current",
      sections: [
        {
          title: "What's New",
          items: [
            "Per-song lyric sync adjustments via right-click → Lyric Sync, Alt + Scroll on the overlay, and a Custom Song Offsets list in Settings.",
            "Switch Lyrics Version picker to choose and remember alternative LRCLIB matches for the active song.",
            "Automatic Windows Light and Dark taskbar theme adaptation, plus manual theme override in Settings.",
            "Smooth horizontal scrolling (marquee) for long active lyric lines.",
            "Auto-hide options when no media is playing or while watching fullscreen video and playing fullscreen games.",
            "Show or hide album art, choose text alignment (Left, Center, or Right), enable click-through when locked, and configure preferred or ignored media apps in Settings.",
          ],
        },
        {
          title: "Fixes & Improvements",
          items: [
            "Fixed vertical clipping on letters with descenders such as g, y, p, q, and j.",
            "Added automatic support for built-in timing offset tags in LRC lyrics.",
          ],
        },
      ],
    },
    {
      version: "0.2.1",
      date: "December 2026",
      tag: null,
      sections: [
        {
          title: "Fixes",
          items: [
            "Fixed an issue where controls in the Settings window remained disabled.",
          ],
        },
      ],
    },
    {
      version: "0.2.0",
      date: "December 2026",
      tag: null,
      sections: [
        {
          title: "What's New",
          items: [
            "Displays the upcoming next lyric below the active line, with a toggle in Settings and menus.",
            "Smooth rising transition animation as lyrics advance line by line.",
            "Automatically prioritizes actively playing media apps and prevents duplicate app instances.",
            "Automatically re-docks after Explorer restarts, display changes, or waking from sleep.",
          ],
        },
        {
          title: "Improvements",
          items: [
            "Reliable offline lyrics cache and faster song switching without stale lyrics.",
            "Lower background CPU usage by removing duplicate media checks and redundant cover art encoding.",
            "Improved taskbar alignment on high-DPI displays (125%–200%).",
            "Default lyric sync offset set to 0 ms with smoother seek-to-start handling.",
          ],
        },
      ],
    },
    {
      version: "0.1.1",
      date: "November 2026",
      tag: null,
      sections: [
        {
          title: "What's New",
          items: [
            "Notifications in the right-click menu and tray whenever a new update is ready.",
            "In-app update details dialog to read release notes and download with one click.",
            "Manual 'Check for Updates' button in the Settings window.",
          ],
        },
        {
          title: "Improvements",
          items: [
            "Official Taskbar Lyrics app icon on the Windows setup installer wizard.",
            "Instant and bandwidth-friendly update checking using smart caching.",
          ],
        },
      ],
    },
    {
      version: "0.1.0",
      date: "Initial Preview",
      tag: null,
      sections: [
        {
          title: "What's New",
          items: [
            "Detects playback and album artwork from Spotify, Apple Music, YouTube, and web browsers.",
            "Displays live synchronized lyrics line by line with timing offset adjustments.",
            "Docks directly on your taskbar without stealing window or keyboard focus.",
            "Dedicated Settings window to customize size, font size, sync offset, and lyric wrapping.",
            "Draggable overlay bar that automatically remembers your custom taskbar position.",
            "Right-click tray and overlay menus for fast access to controls, settings, and release notes.",
            "Offline lyric cache so previously played songs show lyrics without delay.",
          ],
        },
      ],
    },
  ];

  function renderReleaseNotes() {
    changelogBody.textContent = "";
    for (const release of releaseNotes) {
      const entry = document.createElement("article");
      entry.className = "changelog-entry";

      const header = document.createElement("header");
      header.className = "changelog-version-header";

      const title = document.createElement("h3");
      title.className = "changelog-version-title";
      title.textContent = `v${release.version}`;
      header.appendChild(title);

      if (release.tag) {
        const tag = document.createElement("span");
        tag.className = "version-badge";
        tag.textContent = release.tag;
        header.appendChild(tag);
      }

      const date = document.createElement("span");
      date.className = "changelog-date";
      date.textContent = release.date;
      header.appendChild(date);

      entry.appendChild(header);

      for (const section of release.sections) {
        const group = document.createElement("div");
        group.className = "changelog-group";

        const groupTitle = document.createElement("h4");
        groupTitle.className = "changelog-group-title";
        groupTitle.textContent = section.title;
        group.appendChild(groupTitle);

        const list = document.createElement("ul");
        list.className = "changelog-list";
        for (const itemText of section.items) {
          const li = document.createElement("li");
          li.textContent = itemText;
          list.appendChild(li);
        }
        group.appendChild(list);

        entry.appendChild(group);
      }

      changelogBody.appendChild(entry);
    }
  }

  async function openExternalUrl(url) {
    if (!url) return;
    try {
      await window.__TAURI__.core.invoke("open_in_browser", { url });
    } catch {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  }

  async function loadAppInfo() {
    try {
      const info = await window.__TAURI__.core.invoke("get_app_info");
      if (info?.version && appVersionEl) {
        appVersionEl.textContent = `v${info.version}`;
      }
      if (info?.repository) {
        repoUrl = info.repository;
      }
    } catch {
      // Fallback already in DOM
    }
  }

  // Update Modal & Checking Logic
  const checkUpdateBtn = document.getElementById("check-update-btn");
  const checkUpdateBtnText = document.getElementById("check-update-btn-text");
  const updateStatusText = document.getElementById("update-status-text");
  const updateStatusBadge = document.getElementById("update-status-badge");
  const updateModal = document.getElementById("update-modal");
  const closeUpdateBtn = document.getElementById("close-update-btn");
  const dismissUpdateBtn = document.getElementById("dismiss-update-btn");
  const downloadUpdateBtn = document.getElementById("download-update-btn");
  const updateModalBadge = document.getElementById("update-modal-badge");
  const updateInstalledVersion = document.getElementById("update-installed-version");
  const updateNewVersion = document.getElementById("update-new-version");
  const updateReleaseName = document.getElementById("update-release-name");
  const updateReleaseBody = document.getElementById("update-release-body");

  let latestUpdateInfo = null;
  let isCheckingUpdate = false;

  function showUpdateModal(info) {
    if (!updateModal || !info) return;
    if (updateModalBadge) updateModalBadge.textContent = `v${info.latestVersion}`;
    if (updateInstalledVersion) updateInstalledVersion.textContent = `v${info.currentVersion}`;
    if (updateNewVersion) updateNewVersion.textContent = `v${info.latestVersion}`;
    if (updateReleaseName) updateReleaseName.textContent = info.releaseName || `Taskbar Lyrics v${info.latestVersion}`;
    if (updateReleaseBody) {
      updateReleaseBody.textContent = info.releaseNotes?.trim() || "No release notes provided for this version.";
    }
    updateModal.showModal();
  }

  function updateUIStatus(info) {
    if (!info) return;
    latestUpdateInfo = info;

    if (info.updateAvailable) {
      if (updateStatusBadge) {
        updateStatusBadge.hidden = false;
        updateStatusBadge.className = "update-status-pill has-update";
        updateStatusBadge.textContent = "New";
      }
      if (updateStatusText) {
        updateStatusText.textContent = `Update available: v${info.latestVersion}`;
      }
      if (checkUpdateBtnText) {
        checkUpdateBtnText.textContent = "View Update";
      }
    } else {
      if (updateStatusBadge) {
        updateStatusBadge.hidden = true;
      }
      if (updateStatusText) {
        updateStatusText.textContent = "Up to date";
      }
      if (checkUpdateBtnText) {
        checkUpdateBtnText.textContent = "Check for Updates";
      }
    }
  }

  async function performUpdateCheck(manual = false) {
    if (isCheckingUpdate) return;
    isCheckingUpdate = true;
    if (updateStatusText) updateStatusText.textContent = "Checking for updates...";
    if (checkUpdateBtn) checkUpdateBtn.disabled = true;
    if (checkUpdateBtnText) checkUpdateBtnText.textContent = "Checking...";

    try {
      const info = await window.__TAURI__.core.invoke("check_for_updates");
      updateUIStatus(info);
      if (manual && info?.updateAvailable) {
        showUpdateModal(info);
      } else if (manual && !info?.updateAvailable) {
        if (updateStatusText) updateStatusText.textContent = "You're on the latest version.";
      }
    } catch {
      if (updateStatusText) updateStatusText.textContent = "Could not check for updates.";
    } finally {
      isCheckingUpdate = false;
      if (checkUpdateBtn) checkUpdateBtn.disabled = false;
      if (!latestUpdateInfo?.updateAvailable && checkUpdateBtnText) {
        checkUpdateBtnText.textContent = "Check for Updates";
      }
    }
  }

  if (checkUpdateBtn) {
    checkUpdateBtn.addEventListener("click", () => {
      if (latestUpdateInfo?.updateAvailable) {
        showUpdateModal(latestUpdateInfo);
      } else {
        performUpdateCheck(true);
      }
    });
  }

  if (updateModal) {
    const closeUpdate = () => updateModal.close();
    if (closeUpdateBtn) closeUpdateBtn.addEventListener("click", closeUpdate);
    if (dismissUpdateBtn) dismissUpdateBtn.addEventListener("click", closeUpdate);
    if (downloadUpdateBtn) {
      downloadUpdateBtn.addEventListener("click", () => {
        if (latestUpdateInfo?.htmlUrl) {
          openExternalUrl(latestUpdateInfo.htmlUrl);
        } else {
          openExternalUrl(repoUrl);
        }
      });
    }
    updateModal.addEventListener("click", (event) => {
      if (event.target === updateModal) {
        updateModal.close();
      }
    });
  }

  if (openChangelogBtn && changelogModal) {
    renderReleaseNotes();
    openChangelogBtn.addEventListener("click", () => {
      changelogModal.showModal();
    });

    const closeModal = () => {
      changelogModal.close();
    };

    if (closeChangelogBtn) closeChangelogBtn.addEventListener("click", closeModal);
    if (dismissChangelogBtn) dismissChangelogBtn.addEventListener("click", closeModal);

    changelogModal.addEventListener("click", (event) => {
      if (event.target === changelogModal) {
        changelogModal.close();
      }
    });
  }

  if (openGithubBtn) {
    openGithubBtn.addEventListener("click", () => {
      openExternalUrl(repoUrl);
    });
  }

  const tauri = window.__TAURI__;
  if (!tauri?.core?.invoke) {
    setStatus("");
    setError("Taskbar Lyrics Settings needs the desktop app runtime.");
    return;
  }

  if (tauri.event?.listen) {
    tauri.event.listen("settings-opened", loadConfig).catch(() => {});
    tauri.event.listen("config-updated", (event) => mergeExternalConfig(event.payload)).catch(() => {});
    tauri.event.listen("update-status", (event) => updateUIStatus(event.payload)).catch(() => {});
    tauri.event.listen("navigate-section", (event) => {
      const section = event.payload;
      if (section === "about") {
        document.getElementById("about-heading")?.scrollIntoView({ behavior: "smooth" });
      } else if (section === "changelog") {
        changelogModal?.showModal();
      } else if (section === "lyrics-version") {
        openLyricsVersionModal();
      } else if (section === "update") {
        if (latestUpdateInfo?.updateAvailable) {
          showUpdateModal(latestUpdateInfo);
        } else {
          performUpdateCheck(true);
        }
      }
    }).catch(() => {});
  }

  async function loadInitialUpdateStatus() {
    try {
      const cached = await window.__TAURI__.core.invoke("get_update_info");
      if (cached) {
        updateUIStatus(cached);
      }
    } catch {
      // Ignore if not yet fetched
    }
  }

  await Promise.all([loadConfig(), loadAppInfo(), loadInitialUpdateStatus()]);
});
