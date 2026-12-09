<script lang="ts">
  // Céline's panel. In this preview she is not connected to the planner yet
  // (that is phase 4), so a request plays the thinking look and says so.
  type Message = { from: 'you' | 'celine'; text: string };

  let messages = $state<Message[]>([]);
  let thinking = $state(false);
  let draft = $state('');
  const chips = ['Cut to the beat', 'Karaoke captions', 'Teal & orange look'];

  function send(text: string) {
    const request = text.trim();
    if (!request || thinking) return;
    messages.push({ from: 'you', text: request });
    draft = '';
    thinking = true;
    setTimeout(() => {
      thinking = false;
      messages.push({ from: 'celine', text: "I'm not connected in this preview yet. I join the new editor in phase 4, with the same planner as today." });
    }, 2200);
  }
</script>

<aside class="celine" aria-label="Céline">
  {#if thinking}
    <div class="blob a" aria-hidden="true"></div>
    <div class="blob b" aria-hidden="true"></div>
    <div class="blob c" aria-hidden="true"></div>
  {/if}
  <div class="frost">
    <header>
      <div class="orb" class:breathe={thinking} aria-hidden="true"><span></span></div>
      <strong>Céline</strong>
      <span class="status">{thinking ? 'Working' : 'Ready'}</span>
    </header>
    <div class="body">
      {#each messages as message, i (i)}
        <div class="msg {message.from}">{message.text}</div>
      {/each}
      {#if thinking}
        <div class="card">
          <div class="row">Thinking <i class="dot d1"></i><i class="dot d2"></i><i class="dot d3"></i></div>
          <div class="shim" style:width="90%"></div>
          <div class="shim" style:width="64%"></div>
        </div>
      {:else if messages.length === 0}
        <p class="hint">Ask for an edit in plain words. Céline plans it, shows each step, and you keep or undo it.</p>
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
  </div>
</aside>

<style>
  .celine { width: 380px; flex: none; position: relative; overflow: hidden; background: #17151a; display: flex; flex-direction: column; }
  .blob { position: absolute; border-radius: 50%; filter: blur(2px); }
  .a { left: -40px; top: 60px; width: 240px; height: 240px; background: #7a2a46; opacity: .9; animation: driftA 7s ease-in-out infinite; }
  .b { right: -60px; top: 200px; width: 260px; height: 260px; background: #4b2a7a; opacity: .85; animation: driftB 9s ease-in-out infinite; }
  .c { left: 80px; bottom: -60px; width: 220px; height: 220px; background: #a04a5c; opacity: .7; animation: driftC 6s ease-in-out infinite; }
  @keyframes driftA { 0%, 100% { transform: translate(0, 0) scale(1) } 50% { transform: translate(90px, 60px) scale(1.25) } }
  @keyframes driftB { 0%, 100% { transform: translate(0, 0) scale(1.1) } 50% { transform: translate(-80px, -50px) scale(.85) } }
  @keyframes driftC { 0%, 100% { transform: translate(0, 0) } 50% { transform: translate(40px, -80px) } }
  .frost {
    position: relative; margin: 10px; flex: 1; min-height: 0; border-radius: 14px; display: flex; flex-direction: column; overflow: hidden;
    background: rgba(30, 26, 32, .42); border: 1px solid rgba(255, 255, 255, .14);
    backdrop-filter: blur(26px) saturate(1.4); -webkit-backdrop-filter: blur(26px) saturate(1.4);
  }
  header { height: 46px; flex: none; display: flex; align-items: center; gap: 10px; padding: 0 14px; border-bottom: 1px solid rgba(255, 255, 255, .1); }
  header strong { font-size: 13px; }
  .status { margin-left: auto; color: #cfc6d2; }
  .orb { width: 22px; height: 22px; border-radius: 50%; background: rgba(255, 255, 255, .18); border: 1px solid rgba(255, 255, 255, .35); display: grid; place-items: center; }
  .orb span { width: 8px; height: 8px; border-radius: 50%; background: #f2c3d3; }
  .breathe { animation: breathe 2.4s ease-in-out infinite; }
  @keyframes breathe { 0%, 100% { transform: scale(1) } 50% { transform: scale(1.12) } }
  .body { flex: 1; min-height: 0; display: flex; flex-direction: column; gap: 10px; padding: 14px; overflow-y: auto; }
  .msg { max-width: 82%; padding: 9px 12px; border-radius: 12px; line-height: 1.45; user-select: text; }
  .msg.you { align-self: flex-end; background: rgba(110, 38, 61, .75); }
  .msg.celine { align-self: flex-start; background: rgba(255, 255, 255, .08); border: 1px solid rgba(255, 255, 255, .12); }
  .card { display: flex; flex-direction: column; gap: 10px; padding: 12px; border-radius: 12px; background: rgba(255, 255, 255, .08); border: 1px solid rgba(255, 255, 255, .12); }
  .row { display: flex; align-items: center; gap: 6px; }
  .dot { width: 4px; height: 4px; border-radius: 50%; background: #fff; animation: dots 1.2s infinite; }
  .d2 { animation-delay: .15s; } .d3 { animation-delay: .3s; }
  @keyframes dots { 0%, 80%, 100% { opacity: .25; transform: translateY(0) } 40% { opacity: 1; transform: translateY(-3px) } }
  .shim { height: 8px; border-radius: 4px; background: linear-gradient(90deg, rgba(255,255,255,.06) 0, rgba(255,255,255,.22) 50%, rgba(255,255,255,.06) 100%); background-size: 160px 100%; background-repeat: no-repeat; animation: shimmer 1.6s linear infinite; }
  @keyframes shimmer { 0% { background-position: -160px 0 } 100% { background-position: 320px 0 } }
  .hint { margin: 0; color: #bdb6c0; line-height: 1.5; }
  .chips { margin-top: auto; display: flex; flex-wrap: wrap; gap: 6px; }
  .chips button { height: 28px; padding: 0 10px; border-radius: 14px; border: 1px solid rgba(255, 255, 255, .18); background: rgba(255, 255, 255, .06); font-size: 11px; }
  .chips button:hover { background: rgba(255, 255, 255, .12); }
  .ask { display: flex; align-items: center; gap: 8px; height: 42px; flex: none; padding: 0 6px 0 12px; border-radius: 12px; background: rgba(0, 0, 0, .3); border: 1px solid rgba(255, 255, 255, .14); }
  .ask input { flex: 1; min-width: 0; border: 0; background: transparent; color: var(--text); font: inherit; outline: none; }
  .ask button { width: 32px; height: 32px; border: 0; border-radius: 8px; background: var(--wine); color: #fff; }
  .sr { position: absolute; left: -9999px; }
</style>
