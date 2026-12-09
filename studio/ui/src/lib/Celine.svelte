<script lang="ts">
  // Céline's panel: real chat through the engine's AI core. Drafts are
  // previewed in the viewer and only change the project when kept.
  import { onMount } from 'svelte';
  import { askCeline, keepDraft, onCelineSay, onCelineStep, previewDraft, SETUP, type CelineDraft, type Update } from './api';
  import CelineSettings from './CelineSettings.svelte';
  import { liquid } from './liquid';
  import LavaLamp from './LavaLamp.svelte';

  let { playhead, onkept, onundo, onredo, onaction, onpreview, popped = false, onpopout, onclose }: {
    playhead: number;
    popped?: boolean;
    onpopout?: () => void;
    onclose?: () => void;
    onkept: (update: Update) => void;
    onundo: () => void;
    onredo?: () => void;
    onaction?: (name: string) => void;
    onpreview: () => void;
  } = $props();

  type Message = { from: 'you' | 'celine'; text: string; drafts?: CelineDraft[]; kept?: number | null; error?: boolean; setup?: boolean };
  let settings = $state(false);
  let messages = $state<Message[]>([]);
  let thinking = $state(false);
  let steps = $state<string[]>([]);
  let draft = $state('');
  let previewing = $state<number | null>(null);
  let body = $state<HTMLElement>();
  const chips = ['Write the lyrics from my music', 'Add captions to the video', 'Cut on the beat', 'Black and white look'];

  onMount(() => {
    const a = onCelineStep((text) => { if (thinking) steps.push(text); });
    // She tells you what she's about to do before she does it.
    const b = onCelineSay((text) => { if (thinking) messages.push({ from: 'celine', text }); });
    return () => { a(); b(); };
  });
  $effect(() => { void messages.length; void steps.length; body?.scrollTo({ top: body.scrollHeight, behavior: 'smooth' }); });

  const history = () => messages.filter((m) => !m.error).map((m) => `${m.from === 'you' ? 'You' : 'Envy'} · ${m.text}`);

  async function send(text: string) {
    const request = text.trim();
    if (!request || thinking) return;
    const past = history();
    await stopPreview();
    for (const m of messages) if (m.drafts && m.kept === undefined) m.kept = null; // older drafts expire
    messages.push({ from: 'you', text: request });
    draft = '';
    thinking = true;
    steps = [];
    try {
      const answer = await askCeline(request, past, playhead);
      if (answer.action === 'undo') onundo(); else if (answer.action === 'redo') onredo?.(); else if (answer.action) onaction?.(answer.action);
      messages.push({ from: 'celine', text: answer.reply || (answer.drafts.length ? 'Here are some drafts.' : 'I can help with editing and tools in this app.'), drafts: answer.drafts.length ? answer.drafts : undefined });
    } catch (error) {
      const text = String(error);
      const setup = text.startsWith(SETUP);
      messages.push({ from: 'celine', text: setup ? text.slice(SETUP.length) : text, error: true, setup });
    } finally {
      thinking = false;
    }
  }

  async function preview(index: number) {
    previewing = previewing === index ? null : index;
    await previewDraft(previewing);
    onpreview();
  }

  async function stopPreview() {
    if (previewing === null) return;
    previewing = null;
    await previewDraft(null);
    onpreview();
  }

  async function keep(message: Message, index: number) {
    try {
      previewing = null;
      onkept(await keepDraft(index));
      message.kept = index;
    } catch (error) {
      messages.push({ from: 'celine', text: String(error), error: true });
    }
  }

  function undo(message: Message) {
    onundo();
    message.kept = null;
    messages.push({ from: 'celine', text: 'Undone. Your edit is back the way it was.' });
  }
</script>

<aside class="celine glass enter" class:busy={thinking} aria-label="Céline">
  <LavaLamp busy={thinking} />
  <div class="frost" use:liquid={{ radius: 14, strength: 64, blur: 9 }}>
    <header data-tauri-drag-region={popped ? true : undefined}>
      <div class="orb" class:breathe={thinking} aria-hidden="true"><span></span></div>
      <strong>Céline</strong>
      <span class="status">{thinking ? 'Working' : 'Ready'}</span>
      <button class="ib gear" class:on={settings} onclick={() => (settings = !settings)} aria-label="Céline settings" title="Céline settings">⚙</button>
      {#if popped}
        <button class="ib gear" onclick={onclose} aria-label="Close Céline's window" title="Close (Céline goes back into Studio)">✕</button>
      {:else if onpopout}
        <button class="ib gear" onclick={onpopout} aria-label="Open Céline in her own window" title="Pop out into her own window"><svg viewBox="0 0 12 12" aria-hidden="true"><path d="M7 1.5h3.5V5M10.5 1.5 6 6M5 2H2v8h8V7" /></svg></button>
      {/if}
    </header>
    {#if settings}
    <CelineSettings onclose={() => (settings = false)} />
    {:else}
    <div class="body" bind:this={body}>
      {#each messages as message, i (i)}
        <div class="msg {message.from}" class:error={message.error}>{message.text}{#if message.setup}<button class="setup" onclick={() => (settings = true)}>Set up Céline</button>{/if}</div>
        {#if message.drafts}
          {#each message.drafts as d, n (n)}
            <div class="draft" class:on={previewing === n && message.kept === undefined}>
              <strong>{d.title}</strong>
              <ul>{#each d.lines as line}<li>{line}</li>{/each}</ul>
              {#if message.kept === undefined}
                <div class="acts">
                  <button onclick={() => preview(n)}>{previewing === n ? 'Stop preview' : 'Preview'}</button>
                  <button class="keep" onclick={() => keep(message, n)}>Keep</button>
                </div>
              {:else if message.kept === n}
                <div class="acts"><span class="done">Kept</span><button onclick={() => undo(message)}>Undo</button></div>
              {/if}
            </div>
          {/each}
        {/if}
      {/each}
      {#if thinking}
        <div class="card">
          <div class="row">Thinking <i class="dot d1"></i><i class="dot d2"></i><i class="dot d3"></i></div>
          {#each steps as text, n (n)}
            <div class="step" class:live={n === steps.length - 1}><i></i>{text}</div>
          {/each}
          <div class="shim" style:width="90%"></div>
          <div class="shim" style:width="64%"></div>
        </div>
      {:else if messages.length === 0}
        <p class="hint">Chat with Céline or ask for an edit in plain words. She shows a draft first, and nothing changes until you keep it.</p>
      {/if}
      <div class="chips">
        {#each chips as chip}<button onclick={() => send(chip)}>{chip}</button>{/each}
      </div>
      <form class="ask" onsubmit={(e) => { e.preventDefault(); send(draft); }}>
        <label for="ask" class="sr">Ask Céline</label>
        <input id="ask" placeholder="Ask Céline to edit…" bind:value={draft} autocomplete="off" />
        <button type="submit" aria-label="Send" disabled={!draft.trim() || thinking}>↑</button>
      </form>
    </div>
    {/if}
  </div>
</aside>

<style>
  .celine { width: 380px; flex: none; position: relative; overflow: hidden; background: #121115; border-radius: var(--radius); border: 1px solid rgba(255, 255, 255, .08); box-shadow: 0 8px 22px rgba(0, 0, 0, .55), 0 0 0 1px rgba(0, 0, 0, .6); display: flex; flex-direction: column; }
  /* White frosted glass: a milky tint, heavy blur, a bright rim and a sheen
     across the top edge like light catching a pane. */
  .frost {
    position: relative; margin: 10px; flex: 1; min-height: 0; border-radius: 14px; display: flex; flex-direction: column; overflow: hidden;
    background: rgba(255, 255, 255, .1);
    /* Specular rim: bright where light hits the top-left bevel, dim below. */
    box-shadow: inset 1px 1px 0 -0.5px rgba(255, 255, 255, .55), inset -1px -1px 0 -0.5px rgba(255, 255, 255, .2),
      inset 0 0 0 1px rgba(255, 255, 255, .1), 0 10px 28px rgba(0, 0, 0, .35);
    backdrop-filter: blur(28px) saturate(1.6) brightness(1.08); -webkit-backdrop-filter: blur(28px) saturate(1.6) brightness(1.08);
  }
  /* A soft specular highlight that drifts slowly across the top of the pane. */
  .frost::before { content: ''; position: absolute; inset: 0; pointer-events: none; border-radius: inherit;
    background: radial-gradient(120% 50% at 20% -10%, rgba(255, 255, 255, .1), rgba(255, 255, 255, 0) 55%); }
  :global(.liquid-on).frost { background: rgba(255, 255, 255, .1); }
  .frost > :global(*) { position: relative; }
  header strong, .status { text-shadow: 0 1px 3px rgba(0, 0, 0, .6); }
  header { background: rgba(18, 16, 22, .45); height: 46px; flex: none; display: flex; align-items: center; gap: 10px; padding: 0 14px; border-bottom: 1px solid rgba(255, 255, 255, .18); }
  header strong { font-size: 13px; }
  .status { margin-left: auto; color: #cfc6d2; }
  .orb { width: 22px; height: 22px; border-radius: 50%; background: rgba(255, 255, 255, .18); border: 1px solid rgba(255, 255, 255, .35); display: grid; place-items: center; }
  .orb span { width: 8px; height: 8px; border-radius: 50%; background: #f2c3d3; }
  .breathe { animation: breathe 2.4s ease-in-out infinite; }
  @keyframes breathe { 0%, 100% { transform: scale(1) } 50% { transform: scale(1.12) } }
  .body { flex: 1; min-height: 0; display: flex; flex-direction: column; gap: 10px; padding: 14px; overflow-y: auto; }
  .msg { max-width: 82%; padding: 9px 12px; border-radius: 10px; line-height: 1.45; user-select: text; }
  .msg.you { align-self: flex-end; background: rgba(110, 38, 61, .85); border: 1px solid rgba(255, 255, 255, .12); }
  .msg.celine { align-self: flex-start; background: rgba(18, 16, 22, .62); border: 1px solid rgba(255, 255, 255, .16); }
  .card { display: flex; flex-direction: column; gap: 10px; padding: 12px; border-radius: 10px; background: rgba(18, 16, 22, .62); border: 1px solid rgba(255, 255, 255, .12); }
  .row { display: flex; align-items: center; gap: 6px; }
  .dot { width: 4px; height: 4px; border-radius: 50%; background: #fff; animation: dots 1.2s infinite; }
  .d2 { animation-delay: .15s; } .d3 { animation-delay: .3s; }
  @keyframes dots { 0%, 80%, 100% { opacity: .25; transform: translateY(0) } 40% { opacity: 1; transform: translateY(-3px) } }
  .shim { height: 8px; border-radius: 4px; background: linear-gradient(90deg, rgba(255,255,255,.06) 0, rgba(255,255,255,.22) 50%, rgba(255,255,255,.06) 100%); background-size: 160px 100%; background-repeat: no-repeat; animation: shimmer 1.6s linear infinite; }
  @keyframes shimmer { 0% { background-position: -160px 0 } 100% { background-position: 320px 0 } }
  .gear { margin-left: 6px; font-size: 14px; opacity: .7; }
  .gear.on, .gear:hover { opacity: 1; }
  .gear svg { width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.2; }
  .gear + .gear { margin-left: 0; }
  .setup { display: block; margin-top: 8px; height: 28px; padding: 0 12px; border-radius: 8px; border: 0; color: #fff; background: var(--wine); font-weight: 600; }
  .msg.error { border-color: rgba(233, 162, 187, .45); color: #f2d6e0; }
  .draft { display: flex; flex-direction: column; gap: 6px; padding: 10px 12px; border-radius: 10px; background: rgba(18, 16, 22, .66); border: 1px solid rgba(255, 255, 255, .14); }
  .draft.on { border-color: var(--rose); box-shadow: 0 0 0 1px rgba(233, 162, 187, .35); }
  .draft ul { margin: 0; padding-left: 16px; color: #d9d2dc; }
  .acts { display: flex; gap: 6px; align-items: center; }
  .acts button { height: 26px; padding: 0 10px; border-radius: 4px; border: 1px solid rgba(255, 255, 255, .18); background: rgba(255, 255, 255, .06); }
  .acts .keep { background: var(--wine); border-color: var(--wine); color: #fff; }
  .done { color: var(--rose); margin-right: auto; }
  .step { display: flex; align-items: center; gap: 8px; color: #d9d2dc; }
  .step i { width: 6px; height: 6px; border-radius: 50%; background: var(--rose); }
  .step.live i { animation: breathe 1.2s ease-in-out infinite; }
  .hint { margin: 0; padding: 10px 12px; border-radius: 10px; background: rgba(18, 16, 22, .62); border: 1px solid rgba(255, 255, 255, .12); color: #ece8ee; line-height: 1.5; }
  .chips { margin-top: auto; display: flex; flex-wrap: wrap; gap: 6px; }
  .chips button { height: 28px; padding: 0 10px; border-radius: 4px; border: 1px solid rgba(255, 255, 255, .24); background: rgba(18, 16, 22, .62); font-size: 11px; color: #f2eef4; }
  .chips button:hover { background: rgba(40, 34, 46, .8); }
  .ask { display: flex; align-items: center; gap: 8px; height: 42px; flex: none; padding: 0 6px 0 12px; border-radius: 8px; background: rgba(14, 12, 18, .7); border: 1px solid rgba(255, 255, 255, .14); }
  .ask input { flex: 1; min-width: 0; border: 0; background: transparent; color: var(--text); font: inherit; outline: none; }
  .ask button { width: 32px; height: 32px; border: 0; border-radius: 4px; background: var(--wine); color: #fff; }
  .sr { position: absolute; left: -9999px; }
</style>
