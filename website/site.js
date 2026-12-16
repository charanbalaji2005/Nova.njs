const select = id => document.getElementById(id);
const toggle = select('toggle');
function menu(open) {
  toggle.setAttribute('aria-expanded', String(open));
  toggle.textContent = open ? 'Close' : 'Menu';
}
toggle.onclick = () => menu(toggle.getAttribute('aria-expanded') !== 'true');
select('nav').onclick = () => menu(false);
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && toggle.getAttribute('aria-expanded') === 'true') {
    menu(false);
    toggle.focus();
  }
});
function bindCopy(id, source) {
  const button = select(id);
  const label = button.textContent;
  button.onclick = async () => {
  try {
    await navigator.clipboard.writeText(select(source).textContent);
    button.textContent = 'Copied ✓';
  } catch {
    window.getSelection().selectAllChildren(select(source));
    button.textContent = 'Selected — copy manually';
  }
  setTimeout(() => button.textContent = label, 2500);
  };
}
bindCopy('copy', 'commands');
bindCopy('copy-install', 'install-command');
import('./demo/square.js').then(({ square }) => {
  const input = select('input');
  input.disabled = false;
  select('status').textContent = 'WebAssembly ready';
  input.oninput = () => {
    const n = Number(input.value);
    select('answer').value = 'square(' + n + ') = ' + square(n);
  };
  input.oninput();
}).catch(() => select('status').textContent = 'WebAssembly unavailable');
