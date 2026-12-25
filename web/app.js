(() => {
  'use strict';

  const STORAGE_TOKEN = 'wh_token';
  const STORAGE_SENS = 'wh_sens';

  // Extract token from URL once and persist in localStorage
  const params = new URLSearchParams(location.search);
  const urlToken = params.get('t');
  if (urlToken) {
    localStorage.setItem(STORAGE_TOKEN, urlToken);
    params.delete('t');
    const clean = location.pathname + (params.toString() ? '?' + params.toString() : '');
    history.replaceState(null, '', clean);
  }

  let token = localStorage.getItem(STORAGE_TOKEN) || '';
  let sensitivity = parseFloat(localStorage.getItem(STORAGE_SENS) || '1.5');
  let ws = null;
  let retryDelay = 400;
  let reconnectTimer = null;
  let isDraggingVol = false;
  let lastVolSent = 0;
  let volTimeout = null;
  let toastTimer = null;

  const $ = (id) => document.getElementById(id);

  const statusDot = $('statusDot');
  const statusText = $('statusText');
  const hostName = $('hostName');
  const qrSwitchBtn = $('qrSwitchBtn');
  const npArt = $('npArt');
  const npCover = $('npCover');
  const npPlaceholder = $('npPlaceholder');
  const npTitle = $('npTitle');
  const npArtist = $('npArtist');
  const npState = $('npState');
  const playPauseBtn = $('playPauseBtn');
  const playIconPath = $('playIconPath');
  const volSlider = $('volSlider');
  const volValue = $('volValue');
  const muteBtn = $('muteBtn');
  const timerBadge = $('timerBadge');
  const authModal = $('authModal');
  const tokenInput = $('tokenInput');
  const shutdownModal = $('shutdownModal');
  const toastEl = $('toast');

  const ICON_PLAY = 'M8 5v14l11-7z';
  const ICON_PAUSE = 'M6 5h4v14H6zm8 0h4v14h-4z';
  let currentCoverId = 0;

  if (window.WormholeApp && typeof window.WormholeApp.openQrScanner === 'function') {
    qrSwitchBtn.classList.remove('hidden');
    qrSwitchBtn.addEventListener('click', () => {
      vibe(10);
      window.WormholeApp.openQrScanner();
    });
  }

  npCover.addEventListener('error', () => {
    npCover.classList.add('hidden');
    npPlaceholder.classList.remove('hidden');
  });

  function updateMediaUI(media) {
    if (!media) return;
    const title = (media.title || '').trim();
    const artist = (media.artist || '').trim();
    const status = media.status || 'stopped';
    const isPlaying = status === 'playing';
    const coverId = media.cover || 0;

    npTitle.textContent = title || 'Нет активного медиа';
    npArtist.textContent = artist || (title ? ' ' : 'Запустите музыку или видео на ПК');

    if (isPlaying) {
      npState.textContent = '● Играет';
      npState.className = 'np-state';
    } else if (status === 'paused') {
      npState.textContent = 'На паузе';
      npState.className = 'np-state paused';
    } else {
      npState.textContent = '';
      npState.className = 'np-state paused';
    }

    playIconPath.setAttribute('d', isPlaying ? ICON_PAUSE : ICON_PLAY);
    playPauseBtn.classList.toggle('playing', isPlaying);
    npArt.classList.toggle('playing', isPlaying);

    if (coverId !== currentCoverId) {
      currentCoverId = coverId;
      if (coverId > 0) {
        npCover.src = `/api/media/cover?v=${coverId}&t=${encodeURIComponent(token)}`;
        npCover.classList.remove('hidden');
        npPlaceholder.classList.add('hidden');
      } else {
        npCover.removeAttribute('src');
        npCover.classList.add('hidden');
        npPlaceholder.classList.remove('hidden');
      }
    }
  }

  function toast(msg) {
    toastEl.textContent = msg;
    toastEl.classList.remove('hidden');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toastEl.classList.add('hidden'), 2200);
  }

  function vibe(ms = 12) {
    if (navigator.vibrate) navigator.vibrate(ms);
  }

  function setStatus(kind, label) {
    statusDot.className = 'status-dot' + (kind ? ' ' + kind : '');
    statusText.textContent = label;
  }

  function showAuth() {
    authModal.classList.remove('hidden');
    setStatus('err', 'Нет токена');
  }

  function formatTimer(secs) {
    if (!secs || secs <= 0) return '';
    const h = Math.floor(secs / 3600);
    const m = Math.floor((secs % 3600) / 60);
    const s = secs % 60;
    const mm = String(m).padStart(2, '0');
    const ss = String(s).padStart(2, '0');
    return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
  }

  function updateVolumeUI(vol, muted) {
    if (!isDraggingVol) {
      volSlider.value = vol;
      volValue.textContent = muted ? 'Mute' : `${vol}%`;
    }
    muteBtn.classList.toggle('muted', Boolean(muted));
  }

  function updateTimerUI(rem) {
    if (rem > 0) {
      timerBadge.textContent = `⏳ ${formatTimer(rem)}`;
      timerBadge.classList.remove('hidden');
    } else {
      timerBadge.classList.add('hidden');
    }
  }

  function send(obj) {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(obj));
      return true;
    }
    return false;
  }

  function connectWS() {
    if (!token) {
      showAuth();
      return;
    }
    clearTimeout(reconnectTimer);
    if (ws) {
      ws.onclose = null;
      ws.close();
      ws = null;
    }

    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const url = `${proto}//${location.host}/ws?t=${encodeURIComponent(token)}`;
    setStatus('', 'Подключение…');

    try {
      ws = new WebSocket(url);
    } catch {
      scheduleReconnect();
      return;
    }

    ws.onopen = () => {
      retryDelay = 400;
      authModal.classList.add('hidden');
      setStatus('ok', 'Подключено');
    };

    ws.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        if (msg.t === 'init') {
          if (msg.host) hostName.textContent = msg.host;
          updateVolumeUI(msg.vol, msg.mute);
          updateTimerUI(msg.rem);
          if (msg.media) updateMediaUI(msg.media);
        } else if (msg.t === 'vol') {
          updateVolumeUI(msg.v, msg.m);
        } else if (msg.t === 'tmr') {
          updateTimerUI(msg.r);
        } else if (msg.t === 'media') {
          updateMediaUI(msg);
        }
      } catch { /* ignore */ }
    };

    ws.onclose = (ev) => {
      if (ev.code === 1008) {
        showAuth();
        return;
      }
      setStatus('err', 'Офлайн');
      scheduleReconnect();
    };

    ws.onerror = () => {
      setStatus('err', 'Ошибка');
    };
  }

  function scheduleReconnect() {
    clearTimeout(reconnectTimer);
    reconnectTimer = setTimeout(connectWS, retryDelay);
    retryDelay = Math.min(retryDelay * 1.6, 5000);
  }

  async function apiFetch(path, opts = {}) {
    const headers = Object.assign({ 'X-Wormhole-Token': token }, opts.headers || {});
    const res = await fetch(path, Object.assign({}, opts, { headers }));
    if (res.status === 401) {
      showAuth();
      throw new Error('Требуется авторизация');
    }
    return res;
  }

  // Auth modal
  $('saveTokenBtn').addEventListener('click', () => {
    const val = tokenInput.value.trim();
    if (!val) return;
    token = val;
    localStorage.setItem(STORAGE_TOKEN, token);
    authModal.classList.add('hidden');
    connectWS();
  });

  $('statusPill').addEventListener('click', () => {
    vibe(10);
    connectWS();
  });

  // Tabs
  document.querySelectorAll('.nav-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      const target = btn.dataset.tab;
      document.querySelectorAll('.nav-btn').forEach((b) => b.classList.toggle('active', b === btn));
      document.querySelectorAll('.tab').forEach((t) => t.classList.toggle('active', t.id === `tab-${target}`));
      vibe(8);
    });
  });

  // Generic key / hotkey / power / timer buttons
  document.querySelectorAll('[data-key]').forEach((el) => {
    el.addEventListener('click', () => {
      vibe(12);
      send({ t: 'key', k: el.dataset.key });
    });
  });

  document.querySelectorAll('[data-hk]').forEach((el) => {
    el.addEventListener('click', () => {
      vibe(12);
      send({ t: 'hk', c: el.dataset.hk });
    });
  });

  document.querySelectorAll('[data-pwr]').forEach((el) => {
    el.addEventListener('click', () => {
      vibe(18);
      send({ t: 'pwr', a: el.dataset.pwr });
      toast(el.dataset.pwr === 'lock' ? 'Экран заблокирован' : 'Переход в сон…');
    });
  });

  document.querySelectorAll('[data-tmr]').forEach((el) => {
    el.addEventListener('click', () => {
      const m = parseInt(el.dataset.tmr, 10);
      vibe(14);
      send({ t: 'tmr', m });
      toast(m === 0 ? 'Таймер отменён' : `Выключение через ${m} мин`);
    });
  });

  // Shutdown confirmation
  $('shutdownBtn').addEventListener('click', () => {
    vibe(20);
    shutdownModal.classList.remove('hidden');
  });
  $('cancelShutdownBtn').addEventListener('click', () => {
    shutdownModal.classList.add('hidden');
  });
  $('confirmShutdownBtn').addEventListener('click', () => {
    shutdownModal.classList.add('hidden');
    vibe(30);
    send({ t: 'pwr', a: 'shutdown' });
    toast('Выключение ПК…');
  });

  // Volume
  function sendVolumeThrottled(val) {
    const now = performance.now();
    const run = () => {
      lastVolSent = performance.now();
      send({ t: 'vol', v: val });
    };
    if (now - lastVolSent >= 30) {
      run();
    } else {
      clearTimeout(volTimeout);
      volTimeout = setTimeout(run, 30);
    }
  }

  volSlider.addEventListener('pointerdown', () => { isDraggingVol = true; });
  volSlider.addEventListener('input', () => {
    const v = parseInt(volSlider.value, 10);
    volValue.textContent = `${v}%`;
    sendVolumeThrottled(v);
  });
  ['pointerup', 'pointercancel', 'change'].forEach((ev) => {
    volSlider.addEventListener(ev, () => {
      isDraggingVol = false;
      send({ t: 'vol', v: parseInt(volSlider.value, 10) });
    });
  });

  muteBtn.addEventListener('click', () => {
    vibe(14);
    send({ t: 'mute' });
  });

  // Sensitivity selector
  document.querySelectorAll('.sens-btn').forEach((btn) => {
    const val = parseFloat(btn.dataset.sens);
    btn.classList.toggle('active', val === sensitivity);
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      sensitivity = val;
      localStorage.setItem(STORAGE_SENS, String(val));
      document.querySelectorAll('.sens-btn').forEach((b) => b.classList.toggle('active', b === btn));
      vibe(8);
    });
  });

  // Multi-touch trackpad
  const trackpad = $('trackpad');
  const activePointers = new Map();
  let gestureStart = 0;
  let maxPointers = 0;
  let movedDist = 0;
  let lastTapTime = 0;
  let lastTwoMid = null;
  let pendingDx = 0;
  let pendingDy = 0;
  let pendingSx = 0;
  let pendingSy = 0;
  let rafId = null;

  function flushMotion() {
    rafId = null;
    if (Math.abs(pendingDx) >= 0.4 || Math.abs(pendingDy) >= 0.4) {
      send({ t: 'mm', dx: pendingDx, dy: pendingDy });
      pendingDx = 0;
      pendingDy = 0;
    }
    if (Math.abs(pendingSx) >= 1 || Math.abs(pendingSy) >= 1) {
      send({ t: 'mw', dx: pendingSx, dy: pendingSy });
      pendingSx = 0;
      pendingSy = 0;
    }
  }

  function scheduleFlush() {
    if (!rafId) rafId = requestAnimationFrame(flushMotion);
  }

  trackpad.addEventListener('pointerdown', (e) => {
    if (e.target.closest('.sens-group')) return;
    trackpad.setPointerCapture(e.pointerId);
    if (activePointers.size === 0) {
      gestureStart = performance.now();
      maxPointers = 0;
      movedDist = 0;
      lastTwoMid = null;
    }
    activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (activePointers.size > maxPointers) maxPointers = activePointers.size;
    if (activePointers.size === 2) {
      const pts = [...activePointers.values()];
      lastTwoMid = { x: (pts[0].x + pts[1].x) / 2, y: (pts[0].y + pts[1].y) / 2 };
    }
  });

  trackpad.addEventListener('pointermove', (e) => {
    const prev = activePointers.get(e.pointerId);
    if (!prev) return;
    const dx = e.clientX - prev.x;
    const dy = e.clientY - prev.y;
    prev.x = e.clientX;
    prev.y = e.clientY;
    movedDist += Math.hypot(dx, dy);

    if (activePointers.size === 1 && maxPointers === 1) {
      const speed = Math.hypot(dx, dy);
      const accel = 1 + Math.min(speed / 18, 1.4);
      pendingDx += dx * sensitivity * accel;
      pendingDy += dy * sensitivity * accel;
      scheduleFlush();
    } else if (activePointers.size === 2) {
      const pts = [...activePointers.values()];
      const mid = { x: (pts[0].x + pts[1].x) / 2, y: (pts[0].y + pts[1].y) / 2 };
      if (lastTwoMid) {
        pendingSx += (mid.x - lastTwoMid.x) * 4;
        pendingSy += (mid.y - lastTwoMid.y) * 5.5;
        scheduleFlush();
      }
      lastTwoMid = mid;
    }
  });

  function endPointer(e) {
    if (!activePointers.has(e.pointerId)) return;
    activePointers.delete(e.pointerId);
    if (activePointers.size === 0) {
      const dt = performance.now() - gestureStart;
      if (dt < 260 && movedDist < 12) {
        if (maxPointers === 2) {
          vibe(12);
          send({ t: 'mc', b: 'right', a: 'click' });
        } else if (maxPointers === 1) {
          const now = performance.now();
          if (now - lastTapTime < 280) {
            send({ t: 'mc', b: 'left', a: 'dblclick' });
            lastTapTime = 0;
          } else {
            send({ t: 'mc', b: 'left', a: 'click' });
            lastTapTime = now;
          }
          vibe(8);
        }
      }
      lastTwoMid = null;
    }
  }

  trackpad.addEventListener('pointerup', endPointer);
  trackpad.addEventListener('pointercancel', endPointer);

  $('lmbBtn').addEventListener('click', () => { vibe(10); send({ t: 'mc', b: 'left', a: 'click' }); });
  $('rmbBtn').addEventListener('click', () => { vibe(10); send({ t: 'mc', b: 'right', a: 'click' }); });

  // Android-friendly RU/EN keyboard bar
  const kbdForm = $('kbdForm');
  const kbdInput = $('kbdInput');

  kbdForm.addEventListener('submit', (e) => {
    e.preventDefault();
    const text = kbdInput.value;
    if (text.length > 0) {
      send({ t: 'txt', s: text });
      kbdInput.value = '';
    } else {
      send({ t: 'key', k: 'enter' });
    }
    vibe(8);
  });

  kbdInput.addEventListener('keydown', (e) => {
    if (e.key === 'Backspace' && kbdInput.value.length === 0) {
      send({ t: 'key', k: 'backspace' });
    }
  });

  // Drop tab
  const dropText = $('dropText');
  const clipPreview = $('clipPreview');
  const clipContent = $('clipContent');

  $('sendClipBtn').addEventListener('click', async () => {
    const text = dropText.value;
    if (!text) return toast('Введите текст');
    try {
      await apiFetch('/api/clipboard', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ text })
      });
      vibe(12);
      toast('Скопировано в буфер ПК');
    } catch (err) {
      toast('Ошибка: ' + err.message);
    }
  });

  $('openUrlBtn').addEventListener('click', async () => {
    let url = dropText.value.trim();
    if (!url) return toast('Вставьте ссылку');
    if (!/^https?:\/\//i.test(url)) url = 'https://' + url;
    try {
      const res = await apiFetch('/api/open-url', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ url })
      });
      if (!res.ok) throw new Error(await res.text());
      vibe(12);
      toast('Открыто в браузере ПК');
    } catch (err) {
      toast('Ошибка: ' + err.message);
    }
  });

  $('getClipBtn').addEventListener('click', async () => {
    try {
      const res = await apiFetch('/api/clipboard');
      const data = await res.json();
      clipContent.textContent = data.text || '(буфер пуст)';
      clipPreview.classList.remove('hidden');
      vibe(10);
    } catch (err) {
      toast('Ошибка: ' + err.message);
    }
  });

  $('copyPhoneBtn').addEventListener('click', async () => {
    const text = clipContent.textContent;
    if (!text) return;
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
      } else {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        document.body.removeChild(ta);
      }
      vibe(10);
      toast('Скопировано на телефон');
    } catch {
      toast('Не удалось скопировать');
    }
  });

  // File upload with progress
  const fileInput = $('fileInput');
  const progressWrap = $('progressWrap');
  const progressBar = $('progressBar');
  const uploadLog = $('uploadLog');

  fileInput.addEventListener('change', () => {
    const files = fileInput.files;
    if (!files || !files.length) return;
    const fd = new FormData();
    for (const f of files) fd.append('files', f, f.name);

    progressWrap.classList.remove('hidden');
    progressBar.style.width = '0%';

    const xhr = new XMLHttpRequest();
    xhr.open('POST', '/api/upload');
    xhr.setRequestHeader('X-Wormhole-Token', token);

    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) {
        progressBar.style.width = `${Math.round((e.loaded / e.total) * 100)}%`;
      }
    };

    xhr.onload = () => {
      progressWrap.classList.add('hidden');
      fileInput.value = '';
      if (xhr.status === 401) return showAuth();
      if (xhr.status >= 200 && xhr.status < 300) {
        try {
          const data = JSON.parse(xhr.responseText);
          (data.saved || []).forEach((name) => {
            const div = document.createElement('div');
            div.className = 'upload-item';
            div.textContent = `✓ ${name}`;
            uploadLog.prepend(div);
          });
          vibe(16);
          toast(`Сохранено в Downloads: ${(data.saved || []).length}`);
        } catch {
          toast('Файлы загружены');
        }
      } else {
        toast('Ошибка загрузки');
      }
    };

    xhr.onerror = () => {
      progressWrap.classList.add('hidden');
      fileInput.value = '';
      toast('Сбой сети при загрузке');
    };

    xhr.send(fd);
  });

  // Register lightweight service worker
  if ('serviceWorker' in navigator) {
    navigator.serviceWorker.register('/sw.js').catch(() => {});
  }

  // Refresh audio state when tab becomes visible
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible' && (!ws || ws.readyState !== WebSocket.OPEN)) {
      connectWS();
    }
  });

  connectWS();
})();
