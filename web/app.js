(() => {
  'use strict';

  const STORAGE_TOKEN = 'wh_token';
  const STORAGE_SENS = 'wh_sens';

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
  let isDraggingSeek = false;
  let lastVolSent = 0;
  let volTimeout = null;
  let toastTimer = null;
  let pendingPowerAction = null;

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
  const seekWrap = $('seekWrap');
  const npSeek = $('npSeek');
  const npPos = $('npPos');
  const npDur = $('npDur');
  const playPauseBtn = $('playPauseBtn');
  const playIconPath = $('playIconPath');
  const volSlider = $('volSlider');
  const volValue = $('volValue');
  const muteBtn = $('muteBtn');
  const timerBadge = $('timerBadge');
  const authModal = $('authModal');
  const tokenInput = $('tokenInput');
  const powerModal = $('powerModal');
  const powerModalTitle = $('powerModalTitle');
  const mixerModal = $('mixerModal');
  const deviceList = $('deviceList');
  const appList = $('appList');
  const screenModal = $('screenModal');
  const screenImg = $('screenImg');
  const screenStatus = $('screenStatus');
  const pcFilesList = $('pcFilesList');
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

  // Expose hardware volume key hook for native Android APK
  window.__wormholeVolStep = (delta) => {
    send({ t: 'vol_step', d: delta });
  };

  npCover.addEventListener('error', () => {
    npCover.classList.add('hidden');
    npPlaceholder.classList.remove('hidden');
  });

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
    if (!secs || secs <= 0) return '0:00';
    const h = Math.floor(secs / 3600);
    const m = Math.floor((secs % 3600) / 60);
    const s = Math.floor(secs % 60);
    const ss = String(s).padStart(2, '0');
    return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
  }

  function formatBytes(bytes) {
    if (bytes < 1024) return `${bytes} Б`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} КБ`;
    if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} МБ`;
    return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} ГБ`;
  }

  function updateMediaUI(media) {
    if (!media) return;
    const title = (media.title || '').trim();
    const artist = (media.artist || '').trim();
    const status = media.status || 'stopped';
    const isPlaying = status === 'playing';
    const coverId = media.cover || 0;
    const pos = media.pos || 0;
    const dur = media.dur || 0;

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

    if (dur > 0) {
      seekWrap.classList.remove('hidden');
      if (!isDraggingSeek) {
        npSeek.max = dur;
        npSeek.value = Math.min(pos, dur);
        npPos.textContent = formatTimer(pos);
      }
      npDur.textContent = formatTimer(dur);
    } else {
      seekWrap.classList.add('hidden');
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
          if (window.WormholeApp && typeof window.WormholeApp.savePcInfo === 'function') {
            window.WormholeApp.savePcInfo(msg.mac || '', msg.host || '', token);
          }
          updateVolumeUI(msg.vol, msg.mute);
          updateTimerUI(msg.rem);
          if (msg.media) updateMediaUI(msg.media);
        } else if (msg.t === 'vol') {
          updateVolumeUI(msg.v, msg.m);
        } else if (msg.t === 'tmr') {
          updateTimerUI(msg.r);
        } else if (msg.t === 'media') {
          updateMediaUI(msg);
        } else if (msg.t === 'pc_files') {
          loadPcFiles();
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
      if (target === 'drop') loadPcFiles();
      vibe(8);
    });
  });

  // Generic key / hotkey / seek / power / timer buttons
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

  document.querySelectorAll('[data-seek]').forEach((el) => {
    el.addEventListener('click', () => {
      vibe(10);
      send({ t: 'seek', d: parseInt(el.dataset.seek, 10) });
    });
  });

  // Seek slider
  npSeek.addEventListener('pointerdown', () => { isDraggingSeek = true; });
  npSeek.addEventListener('input', () => {
    npPos.textContent = formatTimer(parseInt(npSeek.value, 10));
  });
  ['pointerup', 'pointercancel', 'change'].forEach((ev) => {
    npSeek.addEventListener(ev, () => {
      if (!isDraggingSeek && ev !== 'change') return;
      isDraggingSeek = false;
      send({ t: 'seek_to', p: parseInt(npSeek.value, 10) });
    });
  });

  document.querySelectorAll('[data-pwr]').forEach((el) => {
    el.addEventListener('click', () => {
      const a = el.dataset.pwr;
      vibe(18);
      send({ t: 'pwr', a });
      if (a === 'lock') toast('Экран заблокирован');
      else if (a === 'sleep') toast('Переход в сон…');
      else if (a === 'screen_off') toast('Монитор выключен');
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

  // Power confirmation modal (Shutdown / Reboot)
  function openPowerModal(action, title) {
    pendingPowerAction = action;
    powerModalTitle.textContent = title;
    vibe(20);
    powerModal.classList.remove('hidden');
  }
  $('shutdownBtn').addEventListener('click', () => openPowerModal('shutdown', 'Выключить ПК?'));
  $('rebootBtn').addEventListener('click', () => openPowerModal('reboot', 'Перезагрузить ПК?'));
  $('cancelPowerBtn').addEventListener('click', () => {
    pendingPowerAction = null;
    powerModal.classList.add('hidden');
  });
  $('confirmPowerBtn').addEventListener('click', () => {
    const a = pendingPowerAction;
    pendingPowerAction = null;
    powerModal.classList.add('hidden');
    if (!a) return;
    vibe(30);
    send({ t: 'pwr', a });
    toast(a === 'reboot' ? 'Перезагрузка ПК…' : 'Выключение ПК…');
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

  // Per-app Mixer & Output Device Switcher
  async function loadMixer() {
    deviceList.innerHTML = '<div class="pc-files-hint">Загрузка…</div>';
    appList.innerHTML = '';
    try {
      const res = await apiFetch('/api/audio/mixer');
      const data = await res.json();
      deviceList.innerHTML = '';
      (data.devices || []).forEach((dev) => {
        const b = document.createElement('button');
        b.className = 'btn device-btn' + (dev.active ? ' active' : '');
        b.textContent = (dev.active ? '● ' : '') + dev.name;
        b.addEventListener('click', async () => {
          vibe(12);
          await apiFetch('/api/audio/device', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ id: dev.id })
          });
          toast('Устройство переключено');
          setTimeout(loadMixer, 250);
        });
        deviceList.appendChild(b);
      });

      appList.innerHTML = '';
      if (!data.apps || !data.apps.length) {
        appList.innerHTML = '<div class="pc-files-hint">Нет активных приложений со звуком</div>';
        return;
      }
      data.apps.forEach((app) => {
        const row = document.createElement('div');
        row.className = 'app-row';
        const top = document.createElement('div');
        top.className = 'app-row-top';
        const name = document.createElement('span');
        name.className = 'app-name';
        name.textContent = `${app.name} (${app.vol}%)`;
        const mBtn = document.createElement('button');
        mBtn.className = 'btn app-mute-btn' + (app.mute ? ' muted' : '');
        mBtn.textContent = app.mute ? 'Muted' : 'Mute';
        let isMuted = app.mute;
        mBtn.addEventListener('click', async () => {
          isMuted = !isMuted;
          mBtn.classList.toggle('muted', isMuted);
          mBtn.textContent = isMuted ? 'Muted' : 'Mute';
          await apiFetch('/api/audio/app', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ pid: app.pid, mute: isMuted })
          });
        });
        top.appendChild(name);
        top.appendChild(mBtn);

        const sl = document.createElement('input');
        sl.type = 'range';
        sl.min = '0';
        sl.max = '100';
        sl.value = String(app.vol);
        sl.className = 'slider';
        let appTimer = null;
        sl.addEventListener('input', () => {
          const v = parseInt(sl.value, 10);
          name.textContent = `${app.name} (${v}%)`;
          clearTimeout(appTimer);
          appTimer = setTimeout(() => {
            apiFetch('/api/audio/app', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ pid: app.pid, vol: v })
            }).catch(() => {});
          }, 40);
        });

        row.appendChild(top);
        row.appendChild(sl);
        appList.appendChild(row);
      });
    } catch (err) {
      deviceList.innerHTML = `<div class="pc-files-hint">Ошибка: ${err.message}</div>`;
    }
  }

  $('openMixerBtn').addEventListener('click', () => {
    vibe(10);
    mixerModal.classList.remove('hidden');
    loadMixer();
  });
  $('refreshMixerBtn').addEventListener('click', loadMixer);
  $('closeMixerBtn').addEventListener('click', () => mixerModal.classList.add('hidden'));

  // Screenshot modal
  function loadScreenshot() {
    screenImg.classList.add('hidden');
    screenStatus.textContent = 'Захват экрана…';
    screenStatus.classList.remove('hidden');
    const url = `/api/screenshot?t=${encodeURIComponent(token)}&ts=${Date.now()}`;
    screenImg.onload = () => {
      screenStatus.classList.add('hidden');
      screenImg.classList.remove('hidden');
    };
    screenImg.onerror = () => {
      screenStatus.textContent = 'Не удалось снять скриншот';
    };
    screenImg.src = url;
  }

  $('screenshotBtn').addEventListener('click', () => {
    vibe(12);
    screenModal.classList.remove('hidden');
    loadScreenshot();
  });
  $('refreshScreenBtn').addEventListener('click', loadScreenshot);
  $('closeScreenBtn').addEventListener('click', () => screenModal.classList.add('hidden'));
  $('downloadScreenBtn').addEventListener('click', () => {
    const url = `/api/screenshot?t=${encodeURIComponent(token)}&ts=${Date.now()}`;
    const a = document.createElement('a');
    a.href = url;
    a.download = `wormhole-screen-${Date.now()}.jpg`;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    toast('Сохранение скриншота…');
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

  // Multi-touch trackpad with tap-and-hold drag
  const trackpad = $('trackpad');
  const activePointers = new Map();
  let gestureStart = 0;
  let maxPointers = 0;
  let movedDist = 0;
  let lastTapTime = 0;
  let isDragging = false;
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
      const now = performance.now();
      gestureStart = now;
      maxPointers = 0;
      movedDist = 0;
      lastTwoMid = null;
      if (now - lastTapTime < 260) {
        isDragging = true;
        send({ t: 'mc', b: 'left', a: 'down' });
        vibe(15);
      }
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
      if (isDragging) {
        isDragging = false;
        send({ t: 'mc', b: 'left', a: 'up' });
        lastTapTime = 0;
        lastTwoMid = null;
        return;
      }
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
  $('mmbBtn').addEventListener('click', () => { vibe(10); send({ t: 'mc', b: 'middle', a: 'click' }); });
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

  // PC -> Phone shared files
  async function loadPcFiles() {
    if (!token) return;
    try {
      const res = await apiFetch('/api/pc-files');
      const data = await res.json();
      const files = data.files || [];
      pcFilesList.innerHTML = '';
      if (!files.length) {
        pcFilesList.innerHTML = '<div class="pc-files-hint">Файлов пока нет</div>';
        return;
      }
      files.forEach((f) => {
        const row = document.createElement('div');
        row.className = 'pc-file-row';
        const meta = document.createElement('div');
        meta.className = 'pc-file-meta';
        const name = document.createElement('div');
        name.className = 'pc-file-name';
        name.textContent = f.name;
        const sub = document.createElement('div');
        sub.className = 'pc-file-sub';
        sub.textContent = `${f.src === 'drop' ? 'Из окна Wormhole' : 'Downloads'} • ${formatBytes(f.size)}`;
        meta.appendChild(name);
        meta.appendChild(sub);

        const dl = document.createElement('a');
        dl.className = 'btn accent pc-file-dl';
        dl.textContent = 'Скачать';
        const q = f.src === 'drop'
          ? `src=drop&id=${f.id}&t=${encodeURIComponent(token)}`
          : `src=downloads&name=${encodeURIComponent(f.name)}&t=${encodeURIComponent(token)}`;
        dl.href = `/api/pc-files/download?${q}`;
        dl.setAttribute('download', f.name);

        row.appendChild(meta);
        row.appendChild(dl);
        pcFilesList.appendChild(row);
      });
    } catch { /* ignore */ }
  }

  $('refreshPcFilesBtn').addEventListener('click', loadPcFiles);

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
          loadPcFiles();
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

  if ('serviceWorker' in navigator) {
    navigator.serviceWorker.register('/sw.js').catch(() => {});
  }

  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible' && (!ws || ws.readyState !== WebSocket.OPEN)) {
      connectWS();
    }
  });

  connectWS();
})();
