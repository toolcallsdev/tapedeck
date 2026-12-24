// A Copy button on every command of the guide pages. Without JavaScript there is none, and the commands are plain text.
document.querySelectorAll('.cmd').forEach(cmd => {
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'copy-btn';
  btn.innerHTML = '<i class="ph ph-copy" aria-hidden="true"></i><span>Copy</span>';
  btn.addEventListener('click', async () => {
    const code = cmd.querySelector('code');
    let copied = false;
    try {
      await navigator.clipboard.writeText(code.textContent);
      copied = true;
    } catch {
      getSelection().selectAllChildren(code);  // also leaves it selected, ready to copy by hand
      try { copied = document.execCommand('copy'); } catch { copied = false; }
    }
    if (!copied) return;
    btn.querySelector('span').textContent = 'Copied';
    btn.querySelector('i').className = 'ph ph-check';
    clearTimeout(btn._t);
    btn._t = setTimeout(() => { btn.querySelector('span').textContent = 'Copy'; btn.querySelector('i').className = 'ph ph-copy'; }, 1800);
  });
  cmd.append(btn);
});
