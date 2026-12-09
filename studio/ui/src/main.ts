import { mount } from 'svelte';
import '@fontsource-variable/inter';
import './app.css';
import App from './App.svelte';
import CelineWindow from './CelineWindow.svelte';
import { isCelineWindow } from './lib/api';

export default mount(isCelineWindow ? CelineWindow : App, { target: document.getElementById('app')! });

// No browser menus ("Save image as…") on the editor; text fields keep theirs.
window.addEventListener('contextmenu', (e) => {
  const t = e.target as HTMLElement;
  if (!t.closest('input, textarea, [contenteditable="true"]')) e.preventDefault();
});

// Browser shortcuts that don't belong in an editor: reload, print, find, view source, zoom.
window.addEventListener('keydown', (e) => {
  const k = e.key.toLowerCase();
  const field = (e.target as HTMLElement).closest?.('input, textarea, [contenteditable="true"]');
  if (e.key === 'F5' || e.key === 'F3' || e.key === 'F7' || (e.ctrlKey && ['r', 'p', 'f', 'u', 'g', 'j', 'h', 'd', '0', '+', '-', '='].includes(k) && !(field && k === 'f'))
    || (e.ctrlKey && e.shiftKey && ['i', 'j', 'c', 'r'].includes(k)) || (e.altKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight'))) {
    e.preventDefault();
  }
}, true);
window.addEventListener('wheel', (e) => { if (e.ctrlKey) e.preventDefault(); }, { passive: false });
window.addEventListener('dragstart', (e) => { if (!(e.target as HTMLElement).closest?.('[draggable="true"]')) e.preventDefault(); });
window.addEventListener('selectstart', (e) => { if (!(e.target as HTMLElement).closest?.('input, textarea, [contenteditable="true"], .msg, .error')) e.preventDefault(); });
