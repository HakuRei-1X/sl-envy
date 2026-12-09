<script lang="ts">
  // The inspector for the selected timeline item. The Rust side describes
  // the properties (labels, sections, ranges), so this panel only draws
  // them and sends one `set` edit per change.
  import { inspect, type Edit, type Inspection, type ItemId, type Property, type ProjectView } from './api';

  let { selected, project, onedit }: { selected: ItemId | null; project: ProjectView | null; onedit: (edit: Edit) => void } = $props();

  let shown = $state<Inspection | null>(null);
  let error = $state<string | null>(null);

  // Ask again whenever the selection or the project changes.
  $effect(() => {
    const item = selected;
    void project;
    if (!item) { shown = null; return; }
    let live = true;
    inspect(item).then((result) => { if (live) { shown = result; error = null; } })
      .catch((e) => { if (live) error = String(e); });
    return () => { live = false; };
  });

  const sections = $derived.by(() => {
    const out: [string, Property[]][] = [];
    for (const property of shown?.properties ?? []) {
      const last = out[out.length - 1];
      if (last && last[0] === property.section) last[1].push(property);
      else out.push([property.section, [property]]);
    }
    return out;
  });

  function set(property: Property, value: number | boolean | string) {
    if (!selected || value === property.value) return;
    onedit({ op: 'set', item: selected, key: property.key, value });
  }

  function commitNumber(property: Property, raw: string) {
    const value = Number(raw);
    if (property.control.type !== 'number' || !Number.isFinite(value)) return;
    set(property, Math.min(property.control.max, Math.max(property.control.min, value)));
  }

  const digits = (step: number) => (step >= 1 ? 0 : step >= 0.1 ? 1 : step >= 0.01 ? 2 : 3);
</script>

<aside class="inspector" aria-label="Inspector">
  <div class="bar"><strong>Inspector</strong>{#if shown}<span class="kind">{shown.kind}</span>{/if}</div>
  {#if shown}
    <div class="body">
      <h2 title={shown.title}>{shown.title}</h2>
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
    </div>
  {:else}
    <p class="empty">{error ?? (selected ? 'This item has no settings here yet.' : 'Select a clip, lyric, audio track or image on the timeline to see its settings.')}</p>
  {/if}
</aside>

<style>
  .inspector { width: 320px; flex: none; background: var(--panel); display: flex; flex-direction: column; min-height: 0; }
  .bar { height: 34px; flex: none; display: flex; align-items: center; justify-content: space-between; padding: 0 12px; border-bottom: 1px solid var(--hair); color: var(--muted); }
  .bar strong { color: var(--text); font-weight: 600; }
  .kind { font-size: 11px; padding: 1px 8px; border-radius: 9px; background: var(--wine-deep); color: var(--rose); }
  .body { overflow-y: auto; padding: 4px 12px 16px; }
  h2 { margin: 10px 0 4px; font-size: 13px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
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
  .info { display: flex; justify-content: space-between; gap: 12px; color: var(--muted); }
  .info span:last-child { color: var(--soft); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .empty { margin: 0; padding: 20px 16px; color: var(--muted); line-height: 1.5; }
</style>
