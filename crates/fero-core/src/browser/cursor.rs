//! Soft glowing blue AI cursor overlay and stealth initialization scripts
//! injected into the sandboxed Chromium page via CDP.

/// Stealth script injected before page scripts execute so sites treat the
/// sandboxed browser as a normal interactive Chromium session.
pub const STEALTH_INIT_SCRIPT: &str = r#"(() => {
  try {
    Object.defineProperty(navigator, 'webdriver', {
      get: () => undefined,
      configurable: true
    });
  } catch (_) {}
  try {
    Object.defineProperty(navigator, 'languages', {
      get: () => ['tr-TR', 'tr', 'en-US', 'en'],
      configurable: true
    });
  } catch (_) {}
  try {
    if (!window.chrome) {
      window.chrome = { runtime: {} };
    } else if (!window.chrome.runtime) {
      window.chrome.runtime = {};
    }
  } catch (_) {}
})();"#;

/// Shadow DOM AI cursor overlay with a soft Gaussian-blurred cobalt-to-sky blue
/// motion trail, ambient radial halo, rounded SVG pointer, click ripple, and
/// auto-fading action pill.
///
/// Exposes `window.__feroCursor = { moveTo(x, y, label), clickAt(x, y, label), typeHint(label), getPos() }`.
pub const AI_CURSOR_INIT_SCRIPT: &str = r##"(() => {
  const HOST_ID = '__fero_ai_cursor_host';

  function install() {
    const mountTarget = document.documentElement || document.body;
    if (!mountTarget) {
      document.addEventListener('DOMContentLoaded', install, { once: true });
      return;
    }

    const existingHost = document.getElementById(HOST_ID);
    if (existingHost && window.__feroCursor) {
      return;
    }
    if (existingHost) {
      existingHost.remove();
    }

    const host = document.createElement('div');
    host.id = HOST_ID;
    host.style.cssText =
      'position:fixed;inset:0;width:100vw;height:100vh;pointer-events:none;z-index:2147483647;overflow:hidden;';
    mountTarget.appendChild(host);

    const shadow = host.attachShadow({ mode: 'open' });

    const style = document.createElement('style');
    style.textContent = `
      :host {
        all: initial;
        position: fixed;
        inset: 0;
        pointer-events: none;
        z-index: 2147483647;
      }
      .fero-layer {
        position: fixed;
        inset: 0;
        pointer-events: none;
        overflow: hidden;
      }
      canvas.fero-trail {
        position: fixed;
        inset: 0;
        width: 100vw;
        height: 100vh;
        pointer-events: none;
        filter: blur(1.4px);
      }
      .fero-cursor-wrap {
        position: fixed;
        left: 0;
        top: 0;
        pointer-events: none;
        will-change: transform;
        transform: translate3d(64px, 64px, 0);
      }
      .fero-halo {
        position: absolute;
        left: -30px;
        top: -30px;
        width: 68px;
        height: 68px;
        border-radius: 9999px;
        background: radial-gradient(
          circle,
          rgba(59, 130, 246, 0.48) 0%,
          rgba(37, 99, 235, 0.16) 45%,
          transparent 72%
        );
        filter: blur(4px);
        pointer-events: none;
      }
      .fero-arrow {
        position: relative;
        width: 24px;
        height: 24px;
        display: block;
        transform-origin: 3px 3px;
        transition: transform 90ms ease-out;
        filter: drop-shadow(0 2px 6px rgba(37, 99, 235, 0.55))
          drop-shadow(0 0 10px rgba(96, 165, 250, 0.45));
      }
      .fero-arrow.pressing {
        transform: scale(0.86);
      }
      .fero-pill {
        position: absolute;
        left: 22px;
        top: 16px;
        padding: 4px 10px;
        border-radius: 9999px;
        background: rgba(15, 23, 42, 0.86);
        color: #eff6ff;
        border: 1px solid rgba(96, 165, 250, 0.42);
        box-shadow: 0 4px 14px rgba(15, 23, 42, 0.38), 0 0 12px rgba(59, 130, 246, 0.25);
        font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
        font-size: 11px;
        font-weight: 600;
        letter-spacing: 0.01em;
        line-height: 1.3;
        white-space: nowrap;
        max-width: 220px;
        overflow: hidden;
        text-overflow: ellipsis;
        opacity: 0;
        transform: translateY(3px) scale(0.96);
        transition: opacity 180ms ease, transform 180ms ease;
        backdrop-filter: blur(8px);
      }
      .fero-pill.visible {
        opacity: 1;
        transform: translateY(0) scale(1);
      }
      .fero-ripple {
        position: fixed;
        left: 0;
        top: 0;
        width: 28px;
        height: 28px;
        margin-left: -14px;
        margin-top: -14px;
        border-radius: 9999px;
        border: 2px solid rgba(96, 165, 250, 0.92);
        background: radial-gradient(circle, rgba(59, 130, 246, 0.28) 0%, transparent 70%);
        box-shadow: 0 0 14px rgba(59, 130, 246, 0.65);
        pointer-events: none;
        animation: feroRippleExpand 420ms cubic-bezier(0.16, 1, 0.3, 1) forwards;
      }
      @keyframes feroRippleExpand {
        0% {
          transform: scale(0.28);
          opacity: 0.95;
        }
        100% {
          transform: scale(2.15);
          opacity: 0;
        }
      }
    `;

    const layer = document.createElement('div');
    layer.className = 'fero-layer';

    const canvas = document.createElement('canvas');
    canvas.className = 'fero-trail';
    const ctx = canvas.getContext('2d');

    const wrap = document.createElement('div');
    wrap.className = 'fero-cursor-wrap';

    const halo = document.createElement('div');
    halo.className = 'fero-halo';

    const arrowHolder = document.createElement('div');
    arrowHolder.innerHTML =
      '<svg class="fero-arrow" viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg">' +
      '<path d="M4.2 3.4C3.6 3.1 3 3.6 3.1 4.3L5.6 19.6C5.7 20.3 6.6 20.6 7.1 20.1L10.9 16.1C11.2 15.8 11.6 15.6 12 15.6L18.4 15.5C19.1 15.5 19.5 14.6 18.9 14.1L4.2 3.4Z" ' +
      'fill="#FFFFFF" stroke="#3B82F6" stroke-width="1.6" stroke-linejoin="round" stroke-linecap="round"/>' +
      '</svg>';
    const arrow = arrowHolder.firstElementChild;

    const pill = document.createElement('div');
    pill.className = 'fero-pill';

    wrap.appendChild(halo);
    if (arrow) {
      wrap.appendChild(arrow);
    }
    wrap.appendChild(pill);
    layer.appendChild(canvas);
    layer.appendChild(wrap);
    shadow.appendChild(style);
    shadow.appendChild(layer);

    let posX = 64;
    let posY = 64;
    let trailPoints = [];
    let trailRaf = 0;
    let pillTimer = 0;
    let moveSeq = 0;
    const TRAIL_TTL_MS = 380;

    function resizeCanvas() {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const w = Math.max(1, window.innerWidth || 1280);
      const h = Math.max(1, window.innerHeight || 800);
      canvas.width = Math.floor(w * dpr);
      canvas.height = Math.floor(h * dpr);
      if (ctx) {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      }
    }
    resizeCanvas();
    window.addEventListener('resize', resizeCanvas, { passive: true });

    function setCursorPos(x, y) {
      posX = x;
      posY = y;
      wrap.style.transform = `translate3d(${x.toFixed(1)}px, ${y.toFixed(1)}px, 0)`;
    }

    function showLabel(label) {
      if (!label || typeof label !== 'string' || !label.trim()) {
        return;
      }
      pill.textContent = label.trim();
      pill.classList.add('visible');
      if (pillTimer) {
        clearTimeout(pillTimer);
      }
      pillTimer = setTimeout(() => {
        pill.classList.remove('visible');
        pillTimer = 0;
      }, 1200);
    }

    function spawnRipple(x, y) {
      const ring = document.createElement('div');
      ring.className = 'fero-ripple';
      ring.style.left = `${x.toFixed(1)}px`;
      ring.style.top = `${y.toFixed(1)}px`;
      layer.appendChild(ring);
      setTimeout(() => {
        ring.remove();
      }, 450);
    }

    function drawTrail(now) {
      trailRaf = 0;
      if (!ctx) {
        return;
      }
      const w = window.innerWidth || 1280;
      const h = window.innerHeight || 800;
      ctx.clearRect(0, 0, w, h);

      trailPoints = trailPoints.filter((p) => now - p.t < TRAIL_TTL_MS);
      if (trailPoints.length < 2) {
        return;
      }

      ctx.save();
      ctx.lineCap = 'round';
      ctx.lineJoin = 'round';
      ctx.shadowColor = 'rgba(59, 130, 246, 0.72)';
      ctx.shadowBlur = 14;

      for (let i = 1; i < trailPoints.length; i++) {
        const p0 = trailPoints[i - 1];
        const p1 = trailPoints[i];
        const age = (now - p1.t) / TRAIL_TTL_MS;
        const alpha = Math.max(0, 1 - age);
        const progress = i / trailPoints.length;
        const grad = ctx.createLinearGradient(p0.x, p0.y, p1.x, p1.y);
        grad.addColorStop(0, `rgba(37, 99, 235, ${(alpha * 0.42).toFixed(3)})`);
        grad.addColorStop(1, `rgba(96, 165, 250, ${(alpha * 0.78).toFixed(3)})`);

        ctx.strokeStyle = grad;
        ctx.lineWidth = Math.max(1.5, 2.2 + progress * 6.5 * alpha);
        ctx.beginPath();
        ctx.moveTo(p0.x, p0.y);
        ctx.lineTo(p1.x, p1.y);
        ctx.stroke();
      }
      ctx.restore();

      if (trailPoints.length > 0) {
        trailRaf = requestAnimationFrame(drawTrail);
      }
    }

    function pushTrail(x, y) {
      trailPoints.push({ x, y, t: performance.now() });
      if (trailPoints.length > 48) {
        trailPoints.shift();
      }
      if (!trailRaf) {
        trailRaf = requestAnimationFrame(drawTrail);
      }
    }

    function moveTo(targetX, targetY, label) {
      const tx = Number.isFinite(targetX) ? targetX : posX;
      const ty = Number.isFinite(targetY) ? targetY : posY;
      if (label) {
        showLabel(label);
      }

      const startX = posX;
      const startY = posY;
      const dx = tx - startX;
      const dy = ty - startY;
      const dist = Math.hypot(dx, dy);
      if (dist < 1.5) {
        setCursorPos(tx, ty);
        return Promise.resolve({ x: tx, y: ty });
      }

      const duration = Math.round(Math.max(240, Math.min(360, 220 + dist * 0.16)));
      const midX = (startX + tx) * 0.5;
      const midY = (startY + ty) * 0.5;
      const curveSign = dx >= 0 ? -1 : 1;
      const curveMag = Math.min(48, Math.max(12, dist * 0.14));
      const nx = (-dy / dist) * curveMag * curveSign;
      const ny = (dx / dist) * curveMag * curveSign;
      const ctrlX = midX + nx;
      const ctrlY = midY + ny;

      const mySeq = ++moveSeq;
      const startTime = performance.now();

      return new Promise((resolve) => {
        function step(now) {
          if (mySeq !== moveSeq) {
            resolve({ x: posX, y: posY });
            return;
          }
          const rawT = Math.min(1, (now - startTime) / duration);
          const t = 1 - Math.pow(1 - rawT, 3);
          const inv = 1 - t;
          const x = inv * inv * startX + 2 * inv * t * ctrlX + t * t * tx;
          const y = inv * inv * startY + 2 * inv * t * ctrlY + t * t * ty;

          setCursorPos(x, y);
          pushTrail(x + 3, y + 3);

          if (rawT < 1) {
            requestAnimationFrame(step);
          } else {
            setCursorPos(tx, ty);
            pushTrail(tx + 3, ty + 3);
            resolve({ x: tx, y: ty });
          }
        }
        requestAnimationFrame(step);
      });
    }

    function clickAt(targetX, targetY, label) {
      return moveTo(targetX, targetY, label || 'Tıklanıyor').then((pos) => {
        spawnRipple(pos.x, pos.y);
        if (arrow) {
          arrow.classList.add('pressing');
          setTimeout(() => {
            arrow.classList.remove('pressing');
          }, 110);
        }
        return pos;
      });
    }

    function typeHint(label) {
      showLabel(label || 'Yazılıyor');
      return { x: posX, y: posY };
    }

    function getPos() {
      return { x: posX, y: posY };
    }

    setCursorPos(posX, posY);
    window.__feroCursor = { moveTo, clickAt, typeHint, getPos };

    // Keep cursor mounted even if SPA frameworks replace body/children during hydration.
    if (!window.__feroCursorObserver && typeof MutationObserver !== 'undefined') {
      const obs = new MutationObserver(() => {
        if (!document.getElementById(HOST_ID)) {
          const target = document.documentElement || document.body;
          if (target) {
            target.appendChild(host);
          }
        }
      });
      obs.observe(document.documentElement || mountTarget, { childList: true });
      window.__feroCursorObserver = obs;
    }
  }

  install();
})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_scripts_expose_expected_symbols() {
        assert!(STEALTH_INIT_SCRIPT.contains("webdriver"));
        assert!(STEALTH_INIT_SCRIPT.contains("tr-TR"));
        assert!(STEALTH_INIT_SCRIPT.contains("window.chrome"));

        assert!(AI_CURSOR_INIT_SCRIPT.contains("__fero_ai_cursor_host"));
        assert!(AI_CURSOR_INIT_SCRIPT.contains("window.__feroCursor"));
        assert!(AI_CURSOR_INIT_SCRIPT.contains("moveTo"));
        assert!(AI_CURSOR_INIT_SCRIPT.contains("clickAt"));
        assert!(AI_CURSOR_INIT_SCRIPT.contains("typeHint"));
        assert!(AI_CURSOR_INIT_SCRIPT.contains("getPos"));
    }
}
