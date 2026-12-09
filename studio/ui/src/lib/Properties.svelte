<script lang="ts">
  // Draws a list of properties described by the Rust side, grouped into
  // sections, and reports each change once (on release, Enter or blur).
  import type { Inspection, Property } from './api';

  let { shown, onset }: { shown: Inspection; onset: (property: Property, value: number | boolean | string) => void } = $props();

  const sections = $derived.by(() => {
    const out: [string, Property[]][] = [];
    for (const property of shown.properties) {
      const last = out[out.length - 1];
      if (last && last[0] === property.section) last[1].push(property);
      else out.push([property.section, [property]]);
    }
    return out;
  });

  function set(property: Property, value: number | boolean | string) {
    if (value !== property.value) onset(property, value);
  }

  function commitNumber(property: Property, raw: string) {
    const value = Number(raw);
    if (property.control.type !== 'number' || !Number.isFinite(value)) return;
    set(property, Math.min(property.control.max, Math.max(property.control.min, value)));
  }

  const digits = (step: number) => (step >= 1 ? 0 : step >= 0.1 ? 1 : step >= 0.01 ? 2 : 3);
</script>

      {#each sections as [name, properties] (name)}
  <section>
    <h3>{name}</h3>
    {#each properties as property (property.key)}
      {@const c = property.control}
      {#if c.type === 'number'}
        <label class="row">
          <span>{property.label}</span>
          <input type="range" min={c.min} max={c.max} step={c.step} value={property.value}
            aria-label={property.label} onchange={(e) => commitNumber(property, e.currentTarget.value)} />
          <span class="num">
            <input type="number" min={c.min} max={c.max} step={c.step} value={Number(property.value).toFixed(digits(c.step))}
              aria-label={`${property.label} value`}
              onchange={(e) => commitNumber(property, e.currentTarget.value)}
              onkeydown={(e) => { if (e.key === 'Enter') e.currentTarget.blur(); e.stopPropagation(); }} />
            <em>{c.unit}</em>
          </span>
        </label>
      {:else if c.type === 'toggle'}
        <label class="check">
          <input type="checkbox" checked={Boolean(property.value)} onchange={(e) => set(property, e.currentTarget.checked)} />
          <span>{property.label}</span>
        </label>
      {:else if c.type === 'color'}
        <label class="colorrow">
          <span>{property.label}</span>
          <input type="color" value={String(property.value).slice(0, 7)} onchange={(e) => set(property, e.currentTarget.value)} />
          <code>{String(property.value).slice(0, 7)}</code>
        </label>
      {:else if c.type === 'text'}
        <label class="field">
          <span>{property.label}</span>
          {#if c.multiline}
            <textarea rows="3" value={String(property.value)} onchange={(e) => set(property, e.currentTarget.value)}
              onkeydown={(e) => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); e.currentTarget.blur(); } e.stopPropagation(); }}></textarea>
          {:else}
            <input type="text" value={String(property.value)} onchange={(e) => set(property, e.currentTarget.value)}
              onkeydown={(e) => { if (e.key === 'Enter') e.currentTarget.blur(); e.stopPropagation(); }} />
          {/if}
        </label>
      {:else}
        <div class="info"><span>{property.label}</span><span title={String(property.value)}>{property.value}</span></div>
      {/if}
    {/each}
  </section>
{/each}

<style>
  section { padding: 8px 0 10px; border-bottom: 1px solid var(--hair); display: flex; flex-direction: column; gap: 8px; }
  h3 { margin: 0; font-size: 11px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--muted); }
  .row { display: grid; grid-template-columns: 92px 1fr 76px; align-items: center; gap: 8px; color: var(--soft); }
  .row > span:first-child { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  input[type=range] { width: 100%; accent-color: var(--rose); }
  .num { display: flex; align-items: center; gap: 3px; }
  .num input { width: 58px; height: 24px; padding: 0 5px; border-radius: 5px; border: 1px solid #2c2c31; background: #141416; color: var(--text); font: inherit; font-size: 12px; text-align: right; }
  .num em { font-style: normal; color: var(--muted); font-size: 11px; }
  .check { display: flex; align-items: center; gap: 8px; color: var(--soft); }
  .check input { accent-color: var(--wine); }
  .field { display: flex; flex-direction: column; gap: 5px; color: var(--soft); }
  .field input, .field textarea { padding: 6px 8px; border-radius: 6px; border: 1px solid #2c2c31; background: #141416; color: var(--text); font: inherit; resize: vertical; }
  .field input:focus, .field textarea:focus, .num input:focus { outline: none; border-color: var(--wine); }
  .colorrow { display: grid; grid-template-columns: 1fr 40px 70px; align-items: center; gap: 8px; color: var(--soft); }
  .colorrow input { width: 40px; height: 24px; padding: 0; border: 1px solid #2c2c31; border-radius: 5px; background: none; }
  .colorrow code { color: var(--muted); font-size: 11px; }
  .info { display: flex; justify-content: space-between; gap: 12px; color: var(--muted); }
  .info span:last-child { color: var(--soft); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
</style>
