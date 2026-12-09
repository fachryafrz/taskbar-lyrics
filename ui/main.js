// Taskbar Lyrics Overlay Client Logic (Rendering & 50ms Playback Interpolation)
document.addEventListener("DOMContentLoaded", () => {
  const overlay = document.getElementById("overlay");
  const albumArtContainer = document.getElementById("album-art-container");
  const albumArt = document.getElementById("album-art");
  const lyricSlot = document.getElementById("lyric-slot");
  const activeLyric = document.getElementById("active-lyric");
  const nextLyric = document.getElementById("next-lyric");

  let isDragging = false;
  let startX = 0;
  let startY = 0;
  let isLocked = false;

  let lyricOffsetMs = 0;
  let showSurroundingLyrics = true;
  let wrapLongLyrics = true;
  let currentDisplayedText = "";
  let currentNextText = "";
  let currentHasSurrounding = false;
  let lastLyricIndex = -2; // -2: no track, -1: intro, >=0: lyric index
  let currentTrackKey = "";
  let currentLyrics = []; // [{ timestamp_ms, text }]

  let track = {
    title: "",
    artist: "",
    album: "",
    isrc: null,
    is_playing: false,
    position_ms: 0,
    duration_ms: 0,
    has_media: false,
  };

  // --- 1. Mouse Dragging & Positioning ---
  overlay.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || isLocked) return;
    isDragging = true;
    startX = e.screenX;
    startY = e.screenY;
    overlay.classList.add("dragging");
  });

  window.addEventListener("mousemove", (e) => {
    if (!isDragging) return;
    const dx = e.screenX - startX;
    const dy = e.screenY - startY;
    if (dx !== 0 || dy !== 0) {
      startX = e.screenX;
      startY = e.screenY;
      if (window.__TAURI__ && window.__TAURI__.core) {
        window.__TAURI__.core.invoke("move_window_by", { deltaX: dx, deltaY: dy });
      }
    }
  });

  window.addEventListener("mouseup", () => {
    if (isDragging) {
      isDragging = false;
      overlay.classList.remove("dragging");
      if (window.__TAURI__ && window.__TAURI__.core) {
        window.__TAURI__.core.invoke("save_window_position");
      }
    }
  });

  window.addEventListener("blur", () => {
    if (isDragging) {
      isDragging = false;
      overlay.classList.remove("dragging");
    }
  });

  // --- Context Menu (Right Click) ---
  window.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    if (window.__TAURI__ && window.__TAURI__.core) {
      window.__TAURI__.core.invoke("show_context_menu");
    }
  });

  // --- 2. Display & Slide-Up Transition ---
  function formatLyricLine(line) {
    if (!line || !line.text || line.text.trim().length === 0) {
      return "♪";
    }
    return line.text;
  }

  function setAdjacentLyric(el, text) {
    if (!text) {
      el.textContent = "\u00A0";
      el.classList.add("is-placeholder");
    } else {
      el.textContent = text;
      el.classList.remove("is-placeholder");
    }
  }

  function applyWrapStyle() {
    activeLyric.style.whiteSpace = !showSurroundingLyrics && wrapLongLyrics ? "normal" : "nowrap";
  }

  function clearExitingLyrics() {
    const stale = lyricSlot.querySelectorAll(".lyric-exiting");
    for (const el of stale) {
      el.remove();
    }
  }

  function spawnExitingLyric(text) {
    if (!text) return;
    clearExitingLyrics();

    const exiting = document.createElement("span");
    exiting.className = "lyric lyric-active lyric-exiting";
    exiting.textContent = text;
    exiting.style.top = `${activeLyric.offsetTop}px`;
    if (activeLyric.style.fontSize) {
      exiting.style.fontSize = activeLyric.style.fontSize;
    }
    exiting.style.whiteSpace = activeLyric.style.whiteSpace || "nowrap";
    exiting.setAttribute("aria-hidden", "true");

    lyricSlot.appendChild(exiting);

    const cleanup = () => {
      if (exiting.parentNode) {
        exiting.remove();
      }
    };
    exiting.addEventListener("animationend", cleanup, { once: true });
    setTimeout(cleanup, 360);
  }

  function restartAnimation(el, className) {
    el.classList.remove("slide-up", "crossfade");
    void el.offsetWidth; // Force CSS reflow to restart animation
    el.classList.add(className);
  }

  function updateLyricDisplay(activeText, nextText, hasSurroundingContext, animateDirection = "fade") {
    if (!activeText) return;

    const showAdjacent = showSurroundingLyrics && hasSurroundingContext;
    if (showAdjacent !== currentHasSurrounding || !showAdjacent) {
      currentHasSurrounding = showAdjacent;
      lyricSlot.classList.toggle("no-surrounding", !hasSurroundingContext);
    }

    const nextChanged = nextText !== currentNextText;
    if (nextChanged) {
      currentNextText = nextText;
      setAdjacentLyric(nextLyric, nextText);
      if (animateDirection === "up" && nextText) {
        restartAnimation(nextLyric, "slide-up");
      } else {
        nextLyric.classList.remove("slide-up", "crossfade");
      }
    }

    if (activeText !== currentDisplayedText) {
      const previousText = currentDisplayedText;
      currentDisplayedText = activeText;

      if (animateDirection === "up" && previousText) {
        spawnExitingLyric(previousText);
        activeLyric.textContent = activeText;
        restartAnimation(activeLyric, "slide-up");
      } else {
        clearExitingLyrics();
        activeLyric.textContent = activeText;
        restartAnimation(activeLyric, "crossfade");
      }
    }
  }

  // --- 3. Active Lyric Evaluator ---
  function updateActiveLyric() {
    if (!track.has_media || (!track.title && !track.artist)) {
      lastLyricIndex = -2;
      updateLyricDisplay("Play something to see lyrics", "", false, "fade");
      return;
    }

    const banner = track.title && track.artist
      ? `${track.title} - ${track.artist}`
      : (track.title || "Play something to see lyrics");

    if (!currentLyrics || currentLyrics.length === 0) {
      lastLyricIndex = -2;
      updateLyricDisplay(banner, "", false, "fade");
      return;
    }

    const currentMs = track.position_ms + lyricOffsetMs;
    let foundIdx = -1;

    for (let i = 0; i < currentLyrics.length; i++) {
      if (currentMs >= currentLyrics[i].timestamp_ms) {
        foundIdx = i;
      } else {
        break;
      }
    }

    let direction = "fade";
    if (lastLyricIndex >= -1 && foundIdx > lastLyricIndex) {
      direction = "up";
    }
    lastLyricIndex = foundIdx;

    if (foundIdx < 0) {
      const firstLine = formatLyricLine(currentLyrics[0]);
      updateLyricDisplay(banner, firstLine, true, direction);
    } else {
      const activeText = formatLyricLine(currentLyrics[foundIdx]);
      const nextText = foundIdx + 1 < currentLyrics.length ? formatLyricLine(currentLyrics[foundIdx + 1]) : "";
      updateLyricDisplay(activeText, nextText, true, direction);
    }
  }

  // --- 4. Backend Lyrics Request ---
  async function requestLyricsForTrack(capturedKey, trackInfo) {
    if (!window.__TAURI__?.core?.invoke) return;
    try {
      const result = await window.__TAURI__.core.invoke("fetch_lyrics", {
        title: trackInfo.title,
        artist: trackInfo.artist,
        album: trackInfo.album,
        durationMs: trackInfo.duration_ms,
        isrc: trackInfo.isrc,
      });

      if (!result || currentTrackKey !== capturedKey) {
        return; // Cancelled or superseded by a newer track
      }

      currentLyrics = Array.isArray(result.lines) ? result.lines : [];
      updateActiveLyric();
    } catch (e) {
      console.warn("Lyrics fetch failed:", e);
    }
  }

  // --- 5. Track Synchronization & Handling ---
  function handleTrackUpdate(currentTrack) {
    if (!currentTrack) return;

    const hasValidMedia = currentTrack.has_media && currentTrack.title.trim().length > 0;
    if (!hasValidMedia) {
      track.has_media = false;
      track.is_playing = false;
      currentTrackKey = "";
      currentLyrics = [];
      lastLyricIndex = -2;
      albumArt.src = "placeholder.svg";
      albumArtContainer.classList.remove("hidden");
      updateActiveLyric();
      return;
    }

    if (currentTrack.album_art_changed) {
      albumArt.src = currentTrack.album_art_base64 || "placeholder.svg";
      albumArtContainer.classList.remove("hidden");
    }

    const rawTitle = currentTrack.title.trim();
    const rawArtist = (currentTrack.artist || "").trim();
    const rawAlbum = (currentTrack.album || "").trim();
    const durationMs = currentTrack.duration_ms || 0;
    const key = `${rawTitle.toLowerCase()}:::${rawArtist.toLowerCase()}:::${durationMs}:::${currentTrack.isrc || ""}`;

    const isSongChanged = currentTrackKey !== "" && currentTrackKey !== key;

    if (isSongChanged || currentTrackKey === "") {
      currentTrackKey = key;
      track = {
        title: rawTitle,
        artist: rawArtist,
        album: rawAlbum,
        isrc: currentTrack.isrc || null,
        is_playing: currentTrack.is_playing,
        position_ms: currentTrack.position_ms || 0,
        duration_ms: durationMs,
        has_media: true,
      };

      currentLyrics = [];
      lastLyricIndex = -2;
      updateActiveLyric();

      requestLyricsForTrack(key, track);
      return;
    }

    track.is_playing = currentTrack.is_playing;
    track.has_media = true;
    if (durationMs > 0) {
      track.duration_ms = durationMs;
    }

    // Smart clock synchronization with GSMTC (supports seek to 0 ms)
    if (typeof currentTrack.position_ms === "number" && currentTrack.position_ms >= 0) {
      const diff = Math.abs(currentTrack.position_ms - track.position_ms);
      if (diff > 1200) {
        track.position_ms = currentTrack.position_ms;
      } else if (diff > 200) {
        track.position_ms = Math.round(track.position_ms * 0.2 + currentTrack.position_ms * 0.8);
      }
    }

    updateActiveLyric();
  }

  // --- 6. High-Precision Playback Clock (50ms / 20 FPS) ---
  let lastTick = performance.now();
  setInterval(() => {
    const now = performance.now();
    const delta = now - lastTick;
    lastTick = now;

    if (!track.is_playing) return;
    const maxLimit = track.duration_ms > 0 ? track.duration_ms : Infinity;
    track.position_ms = Math.min(maxLimit, Math.round(track.position_ms + delta));
    updateActiveLyric();
  }, 50);

  // --- 7. Tauri Event & Config Listeners ---
  function updateConfigState(cfg) {
    if (!cfg) return;
    if (cfg.locked !== undefined) {
      isLocked = cfg.locked;
      overlay.classList.toggle("locked", isLocked);
    }
    if (cfg.lyricOffsetMilliseconds !== undefined) {
      lyricOffsetMs = cfg.lyricOffsetMilliseconds;
      updateActiveLyric();
    }
    if (cfg.fontSize) {
      activeLyric.style.fontSize = `${cfg.fontSize}px`;
      const adjacentSize = Math.max(8, Math.round(cfg.fontSize * 0.78));
      nextLyric.style.fontSize = `${adjacentSize}px`;
    }
    if (cfg.showSurroundingLyrics !== undefined) {
      showSurroundingLyrics = cfg.showSurroundingLyrics;
      lyricSlot.classList.toggle("single-line", !showSurroundingLyrics);
      applyWrapStyle();
      updateActiveLyric();
    }
    if (cfg.wrapLongLyrics !== undefined) {
      wrapLongLyrics = cfg.wrapLongLyrics;
      applyWrapStyle();
    }
  }

  if (window.__TAURI__ && window.__TAURI__.event) {
    window.__TAURI__.event.listen("media-update", (event) => {
      handleTrackUpdate(event.payload);
    });

    window.__TAURI__.event.listen("config-updated", (event) => {
      updateConfigState(event.payload);
    });

    window.__TAURI__.event.listen("offset-changed", (event) => {
      if (typeof event.payload === "number") {
        lyricOffsetMs = event.payload;
        updateActiveLyric();
      }
    });

    window.__TAURI__.event.listen("clear-cache", () => {
      if (track.has_media && currentTrackKey) {
        currentLyrics = [];
        lastLyricIndex = -2;
        updateActiveLyric();
        requestLyricsForTrack(currentTrackKey, track);
      }
    });

    if (window.__TAURI__.core && window.__TAURI__.core.invoke) {
      window.__TAURI__.core.invoke("get_config").then(updateConfigState).catch(() => {});
      // One-shot initial media hydration (subsequent updates arrive via media-update events)
      window.__TAURI__.core.invoke("get_current_media").then(handleTrackUpdate).catch(() => {});
    }
  }
});
