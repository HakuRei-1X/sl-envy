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
