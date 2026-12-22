/*
 * GitHub stars button: plain JavaScript version of animate-ui's "GitHub Stars Button"
 * (https://animate-ui.com/docs/primitives/animate/github-stars), with the same parts, springs and timings.
 *
 * Copyright (c) 2025 Elliot Sutton. MIT + Commons Clause License Condition.
 * The full copyright and permission notice is in /assets/licences.txt, with the one for Lucide's star icon.
 */
(() => {
  // animate-ui's values: the count, each rolling digit, and the particles.
  const COUNT = { k: 90, c: 50, m: 1 };
  const DIGIT = { k: 200, c: 20, m: 0.4 };
  const PARTICLES = { count: 6, radius: 30, duration: 800, hold: 50 };
  const still = matchMedia('(prefers-reduced-motion: reduce)');

  function spring({ k, c, m }) {
    let x = 0, v = 0, to = 0;
    return {
      get x() { return x; },
      to(n) { to = n; },
      // Returns true while it moves. 2 ms steps keep it the same at 60 and 120 Hz.
      step(seconds) {
        for (let left = seconds; left > 0; left -= 0.002) {
          const dt = Math.min(left, 0.002);
          v += ((k * (to - x) - c * v) / m) * dt;
          x += v * dt;
        }
        if (Math.abs(v) < 0.01 && Math.abs(to - x) < 0.005) { x = to; v = 0; return false; }
        return true;
      },
    };
  }

  function roller(place) {
    const el = document.createElement('span');
    el.className = 'stars-digit';
    const faces = Array.from({ length: 10 }, (_, n) => {
      const face = document.createElement('span');
      face.textContent = n;
      return el.appendChild(face);
    });
    const s = spring(DIGIT);
    const draw = () => faces.forEach((face, n) => {
      const offset = (((10 + n - (s.x % 10)) % 10) + 10) % 10;
      face.style.transform = `translateY(${(offset > 5 ? offset - 10 : offset) * 100}%)`;
    });
    draw();
    return { el, draw, step: s.step, show: n => s.to(Math.floor(n / place) % 10) };
  }

  function burst(icon) {
    for (let i = 0; i < PARTICLES.count; i++) {
      const angle = (i * 2 * Math.PI) / (PARTICLES.count - 1), dot = document.createElement('span');
      dot.className = 'stars-dot';
      icon.append(dot);
      const time = { duration: PARTICLES.duration, delay: i * PARTICLES.hold, fill: 'both' };
      dot.animate({ translate: ['0 0', `${Math.cos(angle) * PARTICLES.radius}px ${Math.sin(angle) * PARTICLES.radius}px`] },
        { ...time, easing: 'ease-out' });
      dot.animate({ scale: [0, 1, 0], opacity: [0, 1, 0], easing: 'ease-out' }, time).onfinish = () => dot.remove();
    }
  }

  function run(button, stars) {
    const icon = button.querySelector('.stars-icon'), full = icon.querySelector('.stars-full');
    const fill = pct => { full.style.clipPath = `inset(${100 - pct}% 0 0 0)`; };
    const digits = [...String(stars)].map((_, i, all) => roller(10 ** (all.length - 1 - i)));
    const number = document.createElement('span');
    number.className = 'stars-number';
    number.setAttribute('aria-hidden', 'true');
    number.append(...digits.map(d => d.el));
    button.querySelector('.stars-label').replaceWith(number);
    button.setAttribute('aria-label', `tapedeck on GitHub, ${stars} ${stars === 1 ? 'star' : 'stars'}`);
    if (!stars) return;

    if (still.matches) {
      digits.forEach(d => { d.show(stars); while (d.step(0.1)); d.draw(); });
      fill(100);
      return;
    }
    const count = spring(COUNT);
    count.to(stars);
    let shown = 0, last = performance.now();
    requestAnimationFrame(function frame(now) {
      const dt = Math.min(Math.max(now - last, 0) / 1000, 0.064);
      last = now;
      let moving = count.step(dt);
      const n = Math.round(count.x);
      if (n !== shown) {
        shown = n;
        digits.forEach(d => d.show(n));
        // The star stays 10% behind the count until the count is done.
        fill((n / stars) * 100 - (n === stars ? 0 : 10));
        if (n === stars) burst(icon);
      }
      digits.forEach(d => { if (d.step(dt)) moving = true; d.draw(); });
      if (moving) requestAnimationFrame(frame);
    });
  }

  const buttons = document.querySelectorAll('.stars[data-repo]');
  if (!buttons.length) return;
  // No answer, a rate limit or an odd answer: the button stays the plain "Star" link it already is.
  fetch(`https://api.github.com/repos/${buttons[0].dataset.repo}`, { signal: AbortSignal.timeout?.(8000) })
    .then(r => (r.ok ? r.json() : null))
    .then(repo => {
      const stars = repo && repo.stargazers_count;
      if (!Number.isInteger(stars) || stars < 0) return;
      const seen = new IntersectionObserver(entries => entries.forEach(e => {
        if (e.isIntersecting) { seen.unobserve(e.target); run(e.target, stars); }
      }));
      buttons.forEach(b => seen.observe(b));
    })
    .catch(() => {});
})();
