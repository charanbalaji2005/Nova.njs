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
select('copy').onclick = async () => {
  try {
    await navigator.clipboard.writeText(select('commands').textContent);
    select('copy').textContent = 'Copied ✓';
  } catch {
    window.getSelection().selectAllChildren(select('commands'));
    select('copy').textContent = 'Selected — copy manually';
  }
  setTimeout(() => select('copy').textContent = 'Copy commands', 2500);
};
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
