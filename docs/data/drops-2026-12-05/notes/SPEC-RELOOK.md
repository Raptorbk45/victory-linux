# SPEC-RELOOK: contadores `stats: texture_why` y `VICTORY_NO_RELOOK_WATCHED`

- **Repo:** `/home/emilianolx/victorylinux/.scratch/victory-xmem`, rama `sync-upstream`, HEAD `3f7c3e5`.
- **Un solo commit, dos partes:**
  1. contadores (solo con `VICTORY_QUEUE_STATS=1`);
  2. el switch `VICTORY_NO_RELOOK_WATCHED` (apagado por defecto).
- **Con todo apagado el comportamiento es idéntico al de hoy.** Cada punto nuevo sale enseguida con `queuestats::level() == 0` o `relook::mode() == Off`.

Etiquetas: **[L]** leído en el código, **[M]** medido en `/tmp/game-run-pass0.log`, **[I]** inferido.

---

## 0. Resumen

| | Qué | Dónde |
|---|---|---|
| Contador (i) | Motivo por el que un slot entra a la pasada (`view`, `content`, `remapped`, `relook`, `audit`, `backoff`, `other`). Por motivo: slots, subidas, MB subidos, MB de miradas y MB de `compare`. Además, primeras subidas (`first_*`) | `texture/work.rs`, `descriptor/host.rs` (`Waiting.why`), `draw.rs` |
| Contador (ii) | Bytes re-mapeados **dentro** de texturas, total y por origen: `xmem` (`XMemMapPhysicalPages`), `copy` (`CopyPageMappings`), `stream` (DirectStorage), `file` (lecturas del kernel), `gpu` (escrituras de la tarjeta que aterrizaron), `unguard` (guardas devueltas, solo con el switch) | `descriptor/host.rs` (`remapped_by`, `REMAPPED_BY`), `watch.rs`, `queue.rs` |
| Switch (b) | `VICTORY_NO_RELOOK_WATCHED=1`: un slot cuya memoria quedó **sellada** (todas las vistas de sus páginas con guarda, limpias) al leerla para subir no se re-mira a los 4/16/56/176/576 frames. Recibe **una** mirada de auditoría a los `AUDIT_FRAMES` (120) frames y después cada 400. `=verify`: sella y marca, pero re-mira como hoy y cuenta lo que se habría perdido. `=<n>` (n ≥ 2): primera auditoría a los n frames | `texture/relook.rs` (nuevo), `draw.rs`, `watch.rs` (`unguard`) |

Una línea por segundo, solo con `VICTORY_QUEUE_STATS=1`:

```
… INFO stats: texture_why view=41.20/9.80/2.10/0.31/1.95 content=96.00/58.00/11.40/1.20/4.90 remapped=171.00/40.00/7.70/0.90/6.10 relook=540.00/9.00/1.10/8.85/0.40 audit=0.00/0.00/0.00/0.00/0.00 backoff=60.00/0.00/0.00/0.00/0.00 other=0.00/0.00/0.00/0.00/0.00 first_slots=12.00 first_mb=3.10 remap_mb=9.80 remap_span_mb=34.00 remap_xmem_mb=1.10 remap_copy_mb=6.20 remap_stream_mb=2.40 remap_file_mb=0.30 remap_gpu_mb=0.00 remap_unguard_mb=0.00 sealed=0.00 open=0.00 looked_sealed=0.00 audits=0.00 sealed_untold=0.00 seal_ms=0.00
```

(Los números son ilustrativos.)

- Cada motivo es `slots/subidas/MB_subidos/MB_miradas/MB_compare`, todo **por frame**.
- `first_*`, `remap_*`, `sealed`, `open`, `looked_sealed`, `audits` y `sealed_untold` también son por frame.
- `seal_ms` es ms/frame.
- **Para `pass.py`:** el `kv` actual (`(\w+)=([\d.]+)`) toma solo el primer número de los campos con `/`. Usar `re.findall(r'(\w+)=([\d./]+)', s)` y `split('/')`.

---

## 1. Lo leído que sustenta el diseño [L]

### 1.1 Las re-miradas hoy

- **Agenda:** `draw.rs` `heap_textures`, constante `RECHECK_FRAMES = [4, 12, 40, 120, 400]`. Después de cada subida entera, el slot vuelve a la cola con `TextureQueue::recheck` (`checked = (at, len, print, …)`).
- **Los tres lugares que la agendan** (texto a buscar):
  - **A:** `if let Some(((at, len), (print, blank))) = print {` → `host.texture_slot_recheck(… frame + again_in …)`. Es `compare_source` que dio igual, con huella.
  - **B:** `Some((at, len)) => { let (print, blank) = phase(&mut measure, 1, ||` → recheck. Es `compare` igual, sin huella.
  - **C:** `// Whole and uploaded: looked at again (see above).` → recheck, después de `staged`.
- **La mirada** (bloque `if let Some((at, len, print, looks, uploaded, prior)) = host.texture_slot_checked(index)`):
  - `fingerprint_blank`: 3×16 KiB, suma `Kind::Looks`.
  - Si da igual, sigue la escalera: `(_, Some(wait))`; con todo ceros, `BLANK_RECHECK_FRAMES`.
  - Si cambió: `again_in = 1`, `follow_texture(start, end, true)` y se re-sube.
- **El camino `trusted`** (sin leer) solo existe con `prior = Some(..)`, es decir, `watch::writes(.., false)`. Eso es memoria con write-watch del kernel. `writes(.., false)` **rechaza la memoria de vistas** (`refused_as_view`), así que para texturas en páginas físicas del título (vistas) cada re-mirada lee 48 KiB.
- **[M]** 743 llamadas/frame a `fingerprint` en los lentos de `pass0`: 9,8 ms en 762 llamadas, ~12,8 µs cada una.

### 1.2 Cómo una textura deja de re-mirarse sin perder cambios: el sello

- `inplace::texture_stamp(start, end)` devuelve `Some((version, sealed))` solo si **todo** el rango es memoria de vistas. Hace dos cosas:
  - **registra** las páginas: `version != 0` y `OBSERVED`, sin lo cual `texture_write` no avisa;
  - calcula `sealed = watch::guarded_clean(start, end)` (todos los bloques de 64 KiB `PROTECTED` y `PUBLISHED`, sin `BESIDE`), **y** cada página física se muestra en ≤ `MANY_VIEWS` (64) vistas, todas con guarda.
- **`inplace::follow_texture(start, end, true)` pone las guardas:** marca `follow` y llama `watch::writes(.., true)`, que protege la memoria de vistas.
- **Precedente:** el mismo `sealed` es el que usa `refresh_levels` (`texture.rs`) para no hashear niveles de texturas que se refrescan al enviar. Esa vía tiene auditoría `AUDIT_FRAMES = 120`, y su contador "N audit misses" de la línea `unified memory:` está en **0** en toda la corrida `pass0` [M] (14 líneas, todas "0 audit misses"). El comentario de `AUDIT_FRAMES` dice: "No run has found a change by it".

### 1.3 Qué avisa cada forma de cambio

| Forma de cambio | Aviso | Hace due al slot por | ¿Lo ve un slot sellado? |
|---|---|---|---|
| CPU del título escribe por cualquier vista de las páginas | La guarda falla → `open_touched` / `open_faulted` / `written_through` → `inplace::texture_write(…, "cpu fault")` (`watch.rs`, funciones `touched`, `written_through` y el manejador de excepciones) → `note_change` para **todas** las vistas (`p.shown`) → `texture_writes` → `content` | `written_slots` → `changed` (due en el frame) | **Sí:** sellado = todas las vistas con guarda |
| Nuestro DirectStorage, por ventana propia (`xmem::page_window`) | `xmem::pages_written` → `stream_completed` → `writing` (→ `remapped`) + `texture_write(…, "storage")` | `remapped` (frame+1) y `content` | Sí |
| DirectStorage o archivo, por la dirección del título (kernel) | `kernel_writing` / `kernel_will_write` (= `writing`): abre las guardas y llama `remapped` | `remapped` | Sí |
| Nuestras copias de CPU al título (read-backs) | `texture_write(…, "copy")` (`host.rs`) y, si estaba protegida, la falla | `content` | Sí |
| Re-mapeo (`XMemMapPhysicalPages`, `CopyPageMappingsBatchX` → `bind::apply` → `title_memory_unmapping` / `title_memory_remapped`) | `title_memory_changed` → `remapped`; `views_gone` limpia `OBSERVED` | `remapped` | Sí |
| Vista nueva de las mismas páginas en otra dirección (`title_memory_view` → `watch::views_mapped`) | **Ninguno hoy:** `views_mapped` → `unguard` de todas las vistas, sin aviso a la dirección vieja | — | **No.** **Lo arregla el switch:** `unguard` avisa (§3.4) |
| Lectura del kernel de páginas perezosas (`watch::reading`) y `title_memory_freed` | **Ninguno hoy:** `open` → `unguard` | — | **No.** **Lo arregla el switch** con el mismo cambio en `unguard` |
| Escritura de la tarjeta **registrada** (`defer_placed_write` en `shadow.rs`, `defer_page_write` en `draw.rs` → `PlacedFlight`) | `placed_landed` → `WrittenSections::landed` → `texture_writes(…, "gpu")` para todas las vistas, y `card_wrote` → `remapped` (+`BESIDE`) | `content` y `remapped` | Sí |
| Escritura de la tarjeta **no registrada** (un shader o copia del título que escribe memoria del título fuera de esos dos registros) | **Ninguno** | — | **No, y no se puede distinguir a priori por slot.** Ver §3.3 |
| Colas desbordadas: `REMAPPED` (≥32.768 rangos sin pasada, `STALE[2]`, "dropped") y bandeja `content` | `content` colapsa a un rango que cubre todo (no pierde). `REMAPPED` **descarta** | — | Lo cubre la auditoría. **[M]** "(0 dropped)" en las 28 líneas de `pass0` |

### 1.4 Qué cubre hoy `AUDIT_FRAMES`

- **Es una constante** (`texture.rs`, `const AUDIT_FRAMES: u64 = 120;`). **No hay variable de entorno.**
- **Cubre solo los refrescos al enviar** (`refresh_timed` / `refresh_levels`): texturas que se leen por tabla, con staging conservado. Cada 120 frames, por turno de dirección, hashea aunque el sello diga "limpio".
- **Lo que imprime:**
  - un cambio encontrado así suma `VERSION_COUNTS[2]`, que aparece como `… {partial} partial updates, {misses} audit misses` en la línea `unified memory:` (release);
  - en builds diag, también `texture_unguarded_changes` en la línea `copies` (`copystat::C::TexHot`).
- **No cubre** los slots de la pasada por índice: su staging se tira (`unstage`) después de cada subida, así que nunca pasan por `refresh_levels`.
- **Hoy su red son las re-miradas.** El switch las reemplaza por una auditoría propia con el mismo período (§3).

---

## 2. Parte 1: contadores

### 2.1 `crates/victory-gpu/src/texture/work.rs`

Agregar después de `use std::sync::atomic::{AtomicU64, Ordering::Relaxed};`:

```rust
use std::cell::Cell;
```

Después de `static WORK: [AtomicU64; 10] = …;` agregar:

```rust
/// Why a slot of the queue of textures picked by index is due
/// (`crate::descriptor::host::TextureQueue`), for `stats: texture_why`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Why {
    /// Its descriptor was written: a view new to the slot (its first
    /// upload is among these; `first_*` counts those apart).
    #[default]
    View,
    /// Content written under its texture was told (`texture_writes`).
    Content,
    /// Memory under it was mapped, unmapped, or written by the kernel,
    /// DirectStorage or the card (`remapped`).
    Remapped,
    /// A look after a whole upload (`RECHECK_FRAMES`).
    Relook,
    /// An audit look of a sealed slot (`crate::texture::relook`).
    Audit,
    /// Its memory was not there, or no more of it (`later`, `partly`).
    Backoff,
    /// Moved out of a texture block being emptied, and the rest.
    Other,
}

const WHYS: usize = 7;
/// Of each [`Why`]: slots the pass took, uploads, bytes uploaded, bytes of
/// looks, bytes of comparisons.
const TAKEN: usize = 0;
const UPLOADS: usize = 1;
const UP_BYTES: usize = 2;
const LOOK_BYTES: usize = 3;
const COMPARE_BYTES: usize = 4;
static BY_WHY: [[AtomicU64; 5]; WHYS] = [const { [const { AtomicU64::new(0) }; 5] }; WHYS];
/// Uploads to a host copy made in the last second (`crate::pool::fresh`):
/// first uploads, of any [`Why`]; and their bytes.
static FIRST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Where title memory under textures was mapped, unmapped or written from
/// (`crate::descriptor::host::remapped_by`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The title's `XMemMapPhysicalPages` (and the runtime's own mappings).
    Xmem,
    /// The title's `CopyPageMappingsBatchX`, applied on the lane.
    PageCopy,
    /// DirectStorage's writes (`kernel_will_write`, `stream_completed`).
    Stream,
    /// The kernel's reads into title memory (`kernel_writing`: files, and
    /// DirectStorage reading into its destination).
    File,
    /// The card's writes, landed (`watch::card_wrote`).
    Gpu,
    /// Guards given back with nothing else telling (`VICTORY_NO_RELOOK_WATCHED`).
    Unguard,
}

const ORIGINS: usize = 6;
/// Bytes inside textures by [`Origin`]; then all (each range once); then the
/// spans of the slots they made due.
static REMAP: [AtomicU64; ORIGINS + 2] = [const { AtomicU64::new(0) }; ORIGINS + 2];

thread_local! {
    /// The reason of the slot the pass on this thread is at.
    static CURRENT: Cell<Option<Why>> = const { Cell::new(None) };
    /// Who maps title memory on this thread.
    static MAPPING: Cell<Origin> = const { Cell::new(Origin::Xmem) };
}

/// The pass is at a slot due for `why` until this is dropped: what it
/// looks at, compares and uploads meanwhile counts for that reason.
pub(crate) struct Slot(Option<Why>);

impl Slot {
    pub(crate) fn begin(why: Why) -> Slot {
        BY_WHY[why as usize][TAKEN].fetch_add(1, Relaxed);
        Slot(CURRENT.replace(Some(why)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

/// The pass uploaded `bytes` for the slot it is at; `first`: to a host
/// copy made in the last second.
pub(crate) fn uploaded(bytes: u64, first: bool) {
    if crate::queuestats::level() == 0 {
        return;
    }
    let Some(why) = CURRENT.get() else { return };
    BY_WHY[why as usize][UPLOADS].fetch_add(1, Relaxed);
    BY_WHY[why as usize][UP_BYTES].fetch_add(bytes, Relaxed);
    if first {
        FIRST[0].fetch_add(1, Relaxed);
        FIRST[1].fetch_add(bytes, Relaxed);
    }
}

/// `apply` maps the title's page-mapping copies: what it maps counts as theirs.
pub(crate) fn page_copies<R>(apply: impl FnOnce() -> R) -> R {
    let before = MAPPING.replace(Origin::PageCopy);
    let done = apply();
    MAPPING.set(before);
    done
}

/// Who maps title memory on this thread now.
pub(crate) fn mapping_origin() -> Origin {
    MAPPING.get()
}

/// Bytes of `origin`'s ranges inside textures of slots they made due.
pub(crate) fn remap(origin: Origin, bytes: u64) {
    if crate::queuestats::level() != 0 {
        REMAP[origin as usize].fetch_add(bytes, Relaxed);
    }
}

/// Bytes of all ranges inside textures of slots they made due (each range
/// once), and those slots' spans.
pub(crate) fn remap_total(bytes: u64, span: u64) {
    if crate::queuestats::level() != 0 {
        REMAP[ORIGINS].fetch_add(bytes, Relaxed);
        REMAP[ORIGINS + 1].fetch_add(span, Relaxed);
    }
}

#[cfg(test)]
fn current() -> Option<Why> {
    CURRENT.get()
}
```

En `pub(crate) fn add(kind: Kind, bytes: u64)`, reemplazar la última línea `WORK[at].fetch_add(bytes, Relaxed);` por:

```rust
    WORK[at].fetch_add(bytes, Relaxed);
    let by = match kind {
        Kind::Looks => LOOK_BYTES,
        Kind::Compare => COMPARE_BYTES,
        _ => return,
    };
    if let Some(why) = CURRENT.get() {
        BY_WHY[why as usize][by].fetch_add(bytes, Relaxed);
    }
```

En `pub(crate) fn line(frames: f64)`, al final, después del `tracing::info!(target: "stats", top = …, "texture_modes");`:

```rust
    let w: Vec<[u64; 5]> = BY_WHY
        .iter()
        .map(|r| std::array::from_fn(|i| r[i].swap(0, Relaxed)))
        .collect();
    let per = |why: Why| {
        let r = &w[why as usize];
        let mbf = |bytes: u64| bytes as f64 / 1048576.0 / frames;
        format!(
            "{:.2}/{:.2}/{:.2}/{:.2}/{:.2}",
            r[TAKEN] as f64 / frames,
            r[UPLOADS] as f64 / frames,
            mbf(r[UP_BYTES]),
            mbf(r[LOOK_BYTES]),
            mbf(r[COMPARE_BYTES])
        )
    };
    let first: [u64; 2] = std::array::from_fn(|i| FIRST[i].swap(0, Relaxed));
    let r: [u64; ORIGINS + 2] = std::array::from_fn(|i| REMAP[i].swap(0, Relaxed));
    let s = crate::texture::relook::take();
    let n = |count: u64| crate::two(count as f64 / frames);
    use crate::texture::relook::{AUDITS, LOOKED_SEALED, OPEN, SEAL_US, SEALED, UNTOLD};
    tracing::info!(
        target: "stats",
        view = %per(Why::View),
        content = %per(Why::Content),
        remapped = %per(Why::Remapped),
        relook = %per(Why::Relook),
        audit = %per(Why::Audit),
        backoff = %per(Why::Backoff),
        other = %per(Why::Other),
        first_slots = n(first[0]),
        first_mb = mb(first[1]),
        remap_mb = mb(r[ORIGINS]),
        remap_span_mb = mb(r[ORIGINS + 1]),
        remap_xmem_mb = mb(r[Origin::Xmem as usize]),
        remap_copy_mb = mb(r[Origin::PageCopy as usize]),
        remap_stream_mb = mb(r[Origin::Stream as usize]),
        remap_file_mb = mb(r[Origin::File as usize]),
        remap_gpu_mb = mb(r[Origin::Gpu as usize]),
        remap_unguard_mb = mb(r[Origin::Unguard as usize]),
        sealed = n(s[SEALED]),
        open = n(s[OPEN]),
        looked_sealed = n(s[LOOKED_SEALED]),
        audits = n(s[AUDITS]),
        sealed_untold = n(s[UNTOLD]),
        seal_ms = crate::two(s[SEAL_US] as f64 / 1000.0 / frames),
        "texture_why"
    );
```

(`mb` es el closure que ya existe al principio de `line`.)

Tests, dentro de `mod tests` de `work.rs`:

```rust
    #[test]
    fn a_slot_counts_for_its_reason_until_it_is_left() {
        use super::{Why, Slot, current};
        assert_eq!(current(), None);
        {
            let _a = Slot::begin(Why::Relook);
            assert_eq!(current(), Some(Why::Relook));
            {
                let _b = Slot::begin(Why::Content);
                assert_eq!(current(), Some(Why::Content));
            }
            assert_eq!(current(), Some(Why::Relook));
        }
        assert_eq!(current(), None);
    }

    #[test]
    fn page_copies_name_their_mappings_and_only_theirs() {
        use super::{Origin, mapping_origin, page_copies};
        assert_eq!(mapping_origin(), Origin::Xmem);
        assert_eq!(page_copies(mapping_origin), Origin::PageCopy);
        assert_eq!(mapping_origin(), Origin::Xmem);
    }
```

### 2.2 `crates/victory-gpu/src/descriptor/host.rs`

**(a) `struct Waiting`:** agregar al final, después de `away: u64,`:

```rust
    /// Why it is due ([`crate::texture::work::Why`]), for `stats: texture_why`.
    why: crate::texture::work::Why,
    /// Its last whole upload read memory sealed for it: every change of it
    /// from then on is told ([`crate::texture::relook`]).
    sealed: bool,
```

**(b) `TextureQueue::written`:** en el literal `Waiting { … away, }`, agregar `why: crate::texture::work::Why::View, sealed: false,`.

**(c) Reemplazar `fn changed(&mut self, index: u32, frame: u64, due: u64) { … }` entero por:**

```rust
    /// The memory slot `index`'s texture lies in was mapped, unmapped or
    /// written in `frame`: the slot is looked at from frame `due` as one
    /// written now, whatever was known of it (a pass at work on it does
    /// not take it out).
    fn changed(&mut self, index: u32, frame: u64, due: u64) {
        self.changed_why(index, frame, due, crate::texture::work::Why::Other);
    }

    /// [`TextureQueue::changed`], for `why`.
    fn changed_why(&mut self, index: u32, frame: u64, due: u64, why: crate::texture::work::Why) {
        self.writes += 1;
        let write = self.writes;
        let due = self.slots.get(&index).map_or(due, |w| w.due.min(due));
        let (since, waited, away) = self.kept(index);
        self.insert(
            index,
            Waiting {
                due,
                written: frame,
                write,
                looks: 0,
                mapped: 0,
                checked: (0, 0, 0, 0, 0, None),
                since,
                waited,
                away,
                why,
                sealed: false,
            },
        );
    }
```

**(d) `fn later`:** dentro del closure de `edit_wait`, después de `w.away = crate::host::now_ms();`, agregar `w.why = crate::texture::work::Why::Backoff;`.

**(e) `fn partly`:** reemplazar el closure por:

```rust
        self.edit_wait(index, write, |w| {
            (w.due, w.looks, w.mapped) = (due, 0, mapped.max(1));
            w.why = crate::texture::work::Why::Backoff;
        });
```

**(f) `fn recheck`:** dentro del closure, después de `w.checked = (…);`, agregar `w.why = crate::texture::work::Why::Relook;`. **No** tocar `sealed`: una mirada que sigue a otra conserva el sello de la subida.

**(g) Agregar después de `fn checked(…)`:**

```rust
    /// [`crate::texture::relook`]: whether slot `index`'s last whole upload
    /// was sealed, and (`audit`) whether its next look is an audit.
    fn seal(&mut self, index: u32, write: u64, sealed: bool, audit: bool) {
        self.edit_wait(index, write, |w| {
            w.sealed = sealed;
            if audit {
                w.why = crate::texture::work::Why::Audit;
            }
        });
    }

    /// Why slot `index` is due, and whether its last upload was sealed.
    fn why(&self, index: u32) -> Option<(crate::texture::work::Why, bool)> {
        self.slots.get(&index).map(|w| (w.why, w.sealed))
    }
```

**(h) `impl HostHeap`:** después de `pub(crate) fn texture_slot_checked(…)`:

```rust
    /// See [`TextureQueue::why`].
    pub(crate) fn texture_slot_why(&self, index: u32) -> Option<(crate::texture::work::Why, bool)> {
        self.textures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .why(index)
    }

    /// See [`TextureQueue::seal`].
    pub(crate) fn texture_slot_seal(&self, index: u32, write: u64, sealed: bool, audit: bool) {
        self.textures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .seal(index, write, sealed, audit);
    }

    /// Slot `index`, uploaded whole in frame `uploaded` from sealed memory
    /// `at` with fingerprint `print`, is looked at once from frame `due`, as
    /// an audit ([`crate::texture::relook`]).
    pub(crate) fn texture_slot_audit(
        &self,
        index: u32,
        write: u64,
        due: u64,
        at: (u64, u64),
        print: u64,
        uploaded: u64,
    ) {
        let mut textures = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        textures.recheck(index, write, due, at, print, 0, uploaded, None);
        textures.seal(index, write, true, true);
    }
```

**(i) `remapped` → `remapped_by`.** Reemplazar `pub(crate) fn remapped(at: usize, len: usize) {` y su cuerpo por:

```rust
pub(crate) fn remapped(at: usize, len: usize) {
    remapped_by(at, len, crate::texture::work::mapping_origin());
}

/// Ranges of [`REMAPPED`] with who changed them, for `stats: texture_why`
/// (kept only with `VICTORY_QUEUE_STATS`).
static REMAPPED_BY: Mutex<Vec<(u64, u64, crate::texture::work::Origin)>> = Mutex::new(Vec::new());

/// [`remapped`], changed by `origin`.
pub(crate) fn remapped_by(at: usize, len: usize, origin: crate::texture::work::Origin) {
    use std::sync::atomic::Ordering::Relaxed;
    /// Ranges kept until a pass takes them.
    const MOST: usize = 1 << 15;
    let (start, end) = (at as u64, at.saturating_add(len) as u64);
    if end <= SPANNED[0].load(Relaxed) || start >= SPANNED[1].load(Relaxed) {
        return;
    }
    if crate::queuestats::level() != 0 {
        let mut by = REMAPPED_BY.lock().unwrap_or_else(|e| e.into_inner());
        match by.last_mut() {
            Some(last) if last.1 == start && last.2 == origin => last.1 = end,
            _ => {
                if by.len() >= MOST {
                    by.clear();
                }
                by.push((start, end, origin));
            }
        }
    }
    let mut ranges = REMAPPED.lock().unwrap_or_else(|e| e.into_inner());
    STALE[1].fetch_add(1, Relaxed);
    // Pages are mapped one after the other.
    if let Some(last) = ranges.last_mut()
        && last.1 == start
    {
        last.1 = end;
        return;
    }
    if ranges.len() >= MOST {
        // No pass runs (no shader that picks textures by index is bound):
        // the slots there are looked at when they are due, as before.
        STALE[2].fetch_add(ranges.len() as u64, Relaxed);
        ranges.clear();
    }
    ranges.push((start, end));
}
```

El doc comment existente ("The runtime mapped or unmapped title memory …") queda sobre `remapped`. La lógica de `REMAPPED` es la de hoy, sin cambios.

**(j) Agregar una función libre** (por ejemplo, después de `fn join`):

```rust
/// `stats: texture_why`: the bytes of `ranges` (joined) inside the texture
/// of each slot they make due (not those `tabled` says tables read), the
/// spans of those slots, and of each origin's ranges (`by`) the bytes
/// inside them. Per slot, as `written_mb` is.
fn remap_bytes(
    placed: &Spans,
    ranges: &[(u64, u64)],
    by: &[(u64, u64, crate::texture::work::Origin)],
    tabled: impl Fn(u32) -> bool,
) {
    use crate::texture::work;
    let mut spans: std::collections::HashMap<u32, (u64, u64)> = std::collections::HashMap::new();
    let mut inside = 0;
    for &(start, end) in ranges {
        for slot in placed.slots_in(start, end) {
            if tabled(slot) {
                continue;
            }
            if let Some((at, until)) = placed.span_of(slot) {
                inside += work::overlap(start, end, at, until);
                spans.insert(slot, (at, until));
            }
        }
    }
    for &(start, end, origin) in by {
        for slot in placed.slots_in(start, end) {
            if let Some(&(at, until)) = spans.get(&slot) {
                work::remap(origin, work::overlap(start, end, at, until));
            }
        }
    }
    work::remap_total(inside, spans.values().map(|&(at, until)| until - at).sum());
}
```

**(k) `HostHeap::texture_slots_remapped`:**
- En el bloque `// Slots of textures moved out of a block being emptied`, cambiar `textures.changed(slot, frame, frame + 1);` por `textures.changed_why(slot, frame, frame + 1, crate::texture::work::Why::Other);`.
- Reemplazar desde `let mut ranges = std::mem::take(&mut *REMAPPED.lock()…` hasta el `for &slot in &slots { textures.changed(slot, frame, frame + 1); }` final por:

```rust
        let stats = crate::queuestats::level() != 0;
        let by = if stats {
            std::mem::take(&mut *REMAPPED_BY.lock().unwrap_or_else(|e| e.into_inner()))
        } else {
            Vec::new()
        };
        let mut ranges = std::mem::take(&mut *REMAPPED.lock().unwrap_or_else(|e| e.into_inner()));
        if ranges.is_empty() {
            return ready;
        }
        join(&mut ranges);
        let mut slots: Vec<u32> = {
            let placed = self.placed.lock().unwrap_or_else(|e| e.into_inner());
            if stats {
                remap_bytes(&placed, &ranges, &by, |slot| self.tabled_lately(slot, frame));
            }
            ranges
                .iter()
                .flat_map(|&(start, end)| placed.slots_in(start, end))
                .collect()
        };
        slots.sort_unstable();
        slots.dedup();
        slots.retain(|&slot| !self.tabled_lately(slot, frame));
        let mut textures = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        for &slot in &slots {
            textures.changed_why(slot, frame, frame + 1, crate::texture::work::Why::Remapped);
        }
```

(`STALE[3]` y el `return` siguen igual.)

- **Nota [I]:** `REMAPPED_BY` se toma antes que `REMAPPED`. Un rango que llega justo entre las dos tomas se cuenta por origen en esta pasada y en el total en la siguiente. Es despreciable para un promedio por segundo.

**(l) `written_slots`:** al final, cambiar los dos bucles:

```rust
        for &slot in &slots {
            textures.changed_why(slot, frame, frame, crate::texture::work::Why::Content);
        }
        for &slot in &later {
            textures.changed_why(slot, frame, frame + delay, crate::texture::work::Why::Content);
        }
```

**(m) Test** en `mod tests` del mismo archivo, al lado de `texture_rechecks_are_distinct_from_missing_memory_and_overdue_work`:

```rust
    #[test]
    fn the_queue_keeps_why_a_slot_is_due_and_whether_it_was_sealed() {
        use crate::texture::work::Why;
        let mut q = TextureQueue::default();
        q.written(1, 1, 1, false);
        assert_eq!(q.why(1), Some((Why::View, false)));
        let write = q.slots[&1].write;
        q.recheck(1, write, 5, (4096, 4096), 17, 0, 1, None);
        assert_eq!(q.why(1), Some((Why::Relook, false)));
        q.seal(1, write, true, true);
        assert_eq!(q.why(1), Some((Why::Audit, true)));
        // A look after the audit keeps the upload's seal.
        q.recheck(1, write, 9, (4096, 4096), 17, 0, 1, None);
        assert_eq!(q.why(1), Some((Why::Relook, true)));
        q.later(1, write, 10, 8);
        assert_eq!(q.why(1), Some((Why::Backoff, true)));
        // Told of a change: due for it, the seal gone with the upload's look.
        q.changed_why(1, 11, 11, Why::Content);
        assert_eq!(q.why(1), Some((Why::Content, false)));
        assert_eq!(q.checked(1), None);
        q.changed_why(2, 11, 12, Why::Remapped);
        assert_eq!(q.why(2), Some((Why::Remapped, false)));
        // A write the pass was not handed changes nothing.
        q.seal(2, 0, true, true);
        assert_eq!(q.why(2), Some((Why::Remapped, false)));
        q.changed(3, 11, 11);
        assert_eq!(q.why(3), Some((Why::Other, false)));
    }
```

### 2.3 `crates/victory-gpu/src/watch.rs`: origen de cada `remapped`

Hay cuatro apariciones de `crate::descriptor::host::remapped(at, len);`. Por función:

| Función | Reemplazo |
|---|---|
| `pub fn writing(at: usize, len: usize)` | `crate::descriptor::host::remapped_by(at, len, crate::texture::work::Origin::Stream);` |
| `pub fn kernel_writing(at: usize, len: usize) -> KernelWrite` | `crate::descriptor::host::remapped_by(at, len, crate::texture::work::Origin::File);` |
| `pub(crate) fn card_wrote(at: usize, len: usize)` | `crate::descriptor::host::remapped_by(at, len, crate::texture::work::Origin::Gpu);` |
| `fn title_memory_changed(…)` | **Sin cambio:** `remapped` toma `mapping_origin()`, que es `Xmem` o `PageCopy` |

**[L]** `writing` es la exportada `kernel_will_write`, que solo llama DirectStorage (`dstorage.rs` 1525/1558/1617/1642), además de `stream_completed`. `kernel_writing` la llaman `files.rs` y `dstorage::into_destination`. **Por eso `file` y `stream` pueden contar los mismos bytes de una lectura de DirectStorage a su destino.** `remap_mb` (rangos unidos, cada uno una vez) es el total honesto.

### 2.4 `crates/victory-gpu/src/queue.rs`

En `extern "system" fn copy_page_mappings`, dentro del closure `apply`, reemplazar:

```rust
        let done = planned();
```

por:

```rust
        let done = crate::texture::work::page_copies(planned);
```

### 2.5 `crates/victory-gpu/src/draw.rs` (`heap_textures`), parte contadores

**D1.** Inmediatamente después del bloque `let _lease = if !baking { … } else { None };` y antes de `let mut again_in = RECHECK_FRAMES[0];`:

```rust
            // Why the slot is due, and whether its last upload was sealed
            // (`stats: texture_why`, `crate::texture::relook`).
            let why_stats = crate::queuestats::level() != 0;
            let relook_on = crate::texture::relook::on();
            let (why, sealed_slot) = if why_stats || relook_on {
                host.texture_slot_why(index).unwrap_or_default()
            } else {
                Default::default()
            };
            let _why = why_stats.then(|| crate::texture::work::Slot::begin(why));
```

**D5.** Después de `let tabled = crate::texture::is_staged(resource);`:

```rust
            // A host copy made in the last second: its first upload.
            let made_now = why_stats && texture.is_some_and(crate::pool::fresh);
```

**D6.** Inmediatamente después de:

```rust
            let (bytes, whole) = phase(&mut measure, 8, || {
                crate::texture::staged(resource, there.is_none()).unwrap_or((0, true))
            });
```

agregar:

```rust
            if !tabled {
                crate::texture::work::uploaded(
                    if ahead.is_some() { there.unwrap_or(bytes) } else { bytes },
                    made_now,
                );
            }
```

(Las subidas "ahead" no pasan por el staging de la pasada. Se cuentan con los bytes mapeados del título, `there`.)

---

## 3. Parte 2: `VICTORY_NO_RELOOK_WATCHED`

### 3.1 Valores

| Valor | Modo | Efecto |
|---|---|---|
| sin definir, `""`, `0` | `Off` | Hoy, bit a bit |
| `verify` | `Verify` | Sella antes de leer (guardas), marca el slot, **re-mira como hoy**. Cuenta `looked_sealed` y `sealed_untold`. `unguard` avisa. **No es una corrida de rendimiento** |
| `1` o cualquier otro valor no numérico | `On(AUDIT_FRAMES)` | Slot sellado: auditoría a `+120 + index % 31`, después cada `+400 + index % 31` |
| `n` ≥ 2 | `On(n)` | Primera auditoría a los n frames (por ejemplo, `4` conserva la latencia de la primera mirada de hoy) |

### 3.2 Nuevo `crates/victory-gpu/src/texture/relook.rs`

En `crates/victory-gpu/src/texture.rs`:
- después de `pub(crate) mod work;`, agregar `pub(crate) mod relook;`;
- cambiar `const AUDIT_FRAMES: u64 = 120;` a `pub(crate) const AUDIT_FRAMES: u64 = 120;`.

```rust
//! `VICTORY_NO_RELOOK_WATCHED` (off by default): a texture picked by index
//! whose memory is sealed when it is read for a whole upload (every view of
//! its pages guarded and clean, `crate::inplace::texture_stamp`) is not
//! looked at again 4, 16, 56, ... frames later (`crate::draw`
//! `RECHECK_FRAMES`). Every way its bytes change from then on is told and
//! makes its slot due: a write of the title's faults on a guard, the
//! kernel's and DirectStorage's writes are announced, so are mappings and the
//! card's landed writes, and with the switch so is any guard given back
//! (`crate::watch` `unguard`). An audit look after `AUDIT_FRAMES` frames,
//! then every 400, stands for the rest; a texture found changed with nothing
//! told is looked at as before from then on. `verify`: sealed and marked,
//! but looked at as before, the looks that find a marked slot changed with
//! nothing told counted (`sealed_untold`) and warned of. A number of two or
//! more: the first audit after that many frames.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use crate::descriptor::host::HostHeap;
use crate::object::This;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    Verify,
    /// The first audit after this many frames.
    On(u64),
}

fn parse(v: Option<&str>) -> Mode {
    match v.map(str::trim) {
        None | Some("" | "0") => Mode::Off,
        Some("verify") => Mode::Verify,
        Some(n) => match n.parse::<u64>() {
            Ok(n) if n >= 2 => Mode::On(n),
            _ => Mode::On(crate::texture::AUDIT_FRAMES),
        },
    }
}

pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse(std::env::var("VICTORY_NO_RELOOK_WATCHED").ok().as_deref());
        if mode != Mode::Off {
            tracing::info!(
                ?mode,
                "VICTORY_NO_RELOOK_WATCHED: textures picked by index whose memory is sealed when read are audited, not looked at again"
            );
        }
        mode
    })
}

pub(crate) fn on() -> bool {
    mode() != Mode::Off
}

/// Frames between the audits after the first: the last of the looks after
/// a whole upload (`crate::draw` `RECHECK_FRAMES`).
const AUDIT_AGAIN: u64 = 400;
/// The first look after a whole upload (`RECHECK_FRAMES[0]`).
const LOOK_SOON: u64 = 4;

/// Since the last stats line: whole uploads sealed, and not; looks at
/// sealed slots; audit looks; looks that found a sealed slot changed with
/// nothing told; microseconds sealing.
pub(crate) const SEALED: usize = 0;
pub(crate) const OPEN: usize = 1;
pub(crate) const LOOKED_SEALED: usize = 2;
pub(crate) const AUDITS: usize = 3;
pub(crate) const UNTOLD: usize = 4;
pub(crate) const SEAL_US: usize = 5;
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(crate) fn take() -> [u64; 6] {
    std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed))
}

/// Addresses of textures a look found changed with nothing told: looked at
/// as before for the rest of the run.
static UNTOLD_AT: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

fn is_untold(at: u64) -> bool {
    UNTOLD_AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.contains(&at))
}

/// Seals `resource`'s memory from level `first` on before it is read (see
/// [`seal`]).
pub(crate) fn seal_texture(resource: This, first: u32) -> Option<u64> {
    if !on() {
        return None;
    }
    let (at, len) = crate::texture::title_span(resource, first)?;
    seal(at, len)
}

/// Notes the pages of `[at, at + len)` (a write of them is told from now
/// on, `crate::inplace::texture_write`), guards every view of them
/// (`crate::inplace::follow_texture`), and says whether that holds for all
/// of it: its version then. Not for memory that is not the title's views
/// (no guards: the kernel's write watch there, looked at as before), pages
/// in very many views, blocks that could not be guarded, nor a texture a
/// look found changed with nothing told.
pub(crate) fn seal(at: u64, len: u64) -> Option<u64> {
    if !on() || len == 0 || is_untold(at) {
        return None;
    }
    let began = crate::clock::Instant::now();
    let (start, end) = (at as usize, at.saturating_add(len) as usize);
    // The pages noted before the guards are set: a write that faults on
    // one is told.
    let sealed = crate::inplace::texture_stamp(start, end).and_then(|_| {
        crate::inplace::follow_texture(start, end, true);
        crate::inplace::texture_stamp(start, end)
    });
    COUNTS[SEAL_US].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    match sealed {
        Some((version, true)) => Some(version),
        _ => None,
    }
}

/// Whether `[at, at + len)` is still sealed (nothing opened it since).
pub(crate) fn still_sealed(at: u64, len: u64) -> bool {
    matches!(
        crate::inplace::texture_stamp(at as usize, at.saturating_add(len) as usize),
        Some((_, true))
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Looked at again as before (`RECHECK_FRAMES`).
    AsBefore,
    /// An audit after this many frames.
    Audit(u64),
}

/// What follows a whole upload: `sealed`, the memory was sealed before it
/// was read and still is; `blank`, it read all zeros (looked at as before,
/// `BLANK_RECHECK_FRAMES`); `again_in`, the first look as the pass has it (1:
/// a look just found it changed with nothing told).
pub(crate) fn plan(mode: Mode, sealed: bool, blank: bool, again_in: u64) -> Plan {
    match mode {
        Mode::On(first) if sealed && !blank && again_in > 1 => Plan::Audit(first),
        _ => Plan::AsBefore,
    }
}

/// After a whole upload of slot `index` (or a comparison that found its
/// host copy holding the bytes) from memory `at` with fingerprint `print`:
/// looked at again as before, or audited (see [`plan`]). `sealed`: what
/// [`seal_texture`] said before the read.
#[allow(clippy::too_many_arguments)]
pub(crate) fn after_upload(
    host: &HostHeap,
    index: u32,
    write: u64,
    frame: u64,
    again_in: u64,
    at: (u64, u64),
    print: u64,
    blank: bool,
    watch: Option<u64>,
    sealed: Option<u64>,
) {
    let mode = mode();
    if mode == Mode::Off {
        host.texture_slot_recheck(index, write, frame + again_in, at, print, 0, frame, watch);
        return;
    }
    let sealed = sealed.is_some() && still_sealed(at.0, at.1) && !is_untold(at.0);
    COUNTS[if sealed { SEALED } else { OPEN }].fetch_add(1, Relaxed);
    match plan(mode, sealed, blank, again_in) {
        Plan::Audit(first) => host.texture_slot_audit(
            index,
            write,
            frame + first + u64::from(index % 31),
            at,
            print,
            frame,
        ),
        Plan::AsBefore => {
            host.texture_slot_recheck(index, write, frame + again_in, at, print, 0, frame, watch);
            host.texture_slot_seal(index, write, sealed, false);
        }
    }
}

/// A look at slot `index`: `sealed`, its last upload was; `audit`, this is
/// an audit look.
pub(crate) fn looked(sealed: bool, audit: bool) {
    if sealed {
        COUNTS[LOOKED_SEALED].fetch_add(1, Relaxed);
    }
    if audit {
        COUNTS[AUDITS].fetch_add(1, Relaxed);
    }
}

/// An audit found slot `index` as it was: audited again in
/// [`AUDIT_AGAIN`] frames while its memory stays sealed, else looked at as
/// before.
#[allow(clippy::too_many_arguments)]
pub(crate) fn audit_again(
    host: &HostHeap,
    index: u32,
    write: u64,
    frame: u64,
    at: (u64, u64),
    print: u64,
    uploaded: u64,
) {
    if still_sealed(at.0, at.1) && !is_untold(at.0) {
        host.texture_slot_audit(
            index,
            write,
            frame + AUDIT_AGAIN + u64::from(index % 31),
            at,
            print,
            uploaded,
        );
    } else {
        host.texture_slot_recheck(index, write, frame + LOOK_SOON, at, print, 0, uploaded, None);
        host.texture_slot_seal(index, write, false, false);
    }
}

/// A look found sealed slot `index`'s texture at `at` changed with nothing
/// told: the seal missed a way it changes. Looked at as before from now on.
pub(crate) fn untold(at: u64, index: u32, audit: bool) {
    UNTOLD_AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(at);
    COUNTS[UNTOLD].fetch_add(1, Relaxed);
    // (`COUNTS` is taken every second; the warning counts since the start.)
    static SINCE_START: AtomicU64 = AtomicU64::new(0);
    let all = SINCE_START.fetch_add(1, Relaxed) + 1;
    if all.is_power_of_two() {
        tracing::warn!(
            slot = index,
            at = format_args!("{at:#x}"),
            audit,
            so_far = all,
            "VICTORY_NO_RELOOK_WATCHED: a look found a sealed texture changed with nothing told; it is looked at as before from now on"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, Plan, parse, plan};

    #[test]
    fn the_switch_is_off_unless_set() {
        assert_eq!(parse(None), Mode::Off);
        assert_eq!(parse(Some("")), Mode::Off);
        assert_eq!(parse(Some("0")), Mode::Off);
        assert_eq!(parse(Some("verify")), Mode::Verify);
        assert_eq!(parse(Some("1")), Mode::On(crate::texture::AUDIT_FRAMES));
        assert_eq!(parse(Some("yes")), Mode::On(crate::texture::AUDIT_FRAMES));
        assert_eq!(parse(Some("4")), Mode::On(4));
    }

    #[test]
    fn only_a_sealed_filled_texture_nothing_caught_changing_is_audited() {
        let on = Mode::On(120);
        assert_eq!(plan(on, true, false, 4), Plan::Audit(120));
        assert_eq!(plan(on, false, false, 4), Plan::AsBefore);
        assert_eq!(plan(on, true, true, 4), Plan::AsBefore);
        assert_eq!(plan(on, true, false, 1), Plan::AsBefore);
        assert_eq!(plan(Mode::Verify, true, false, 4), Plan::AsBefore);
        assert_eq!(plan(Mode::Off, true, false, 4), Plan::AsBefore);
    }
}
```

### 3.3 `draw.rs` (`heap_textures`), parte switch

D1 (§2.5) ya trae `relook_on`, `why` y `sealed_slot`.

**D2.** Dentro de `if let Some((at, len, print, looks, uploaded, prior)) = host.texture_slot_checked(index) {`, como primera línea del bloque:

```rust
                let audit = why == crate::texture::work::Why::Audit;
                if relook_on {
                    crate::texture::relook::looked(sealed_slot, audit);
                }
```

**D3.** Dentro de `if same {`, inmediatamente después de `HEAP_TEXTURES_RECHECKED[0].fetch_add(1, Ordering::Relaxed);`:

```rust
                    if audit {
                        crate::texture::relook::audit_again(
                            host,
                            index,
                            write,
                            frame,
                            (at, len),
                            print,
                            uploaded,
                        );
                        continue;
                    }
```

**D4.** Justo después de que se cierra `if same { … continue; }` y antes de `if crate::texture::action_memory::on() {`:

```rust
                if sealed_slot {
                    // Nothing told of this change: the seal missed a way it changes.
                    crate::texture::relook::untold(at, index, audit);
                }
```

**D7.** Antes de `let (same, print) = if tabled {`:

```rust
            // `VICTORY_NO_RELOOK_WATCHED`: its memory guarded before it is
            // read, so a write from here on is told (`crate::texture::relook`).
            let sealed = if tabled {
                None
            } else {
                crate::texture::relook::seal_texture(resource, first)
            };
```

**D8: los tres sitios de agenda.**

Sitio **A** (dentro de `if let Some(((at, len), (print, blank))) = print {`). Reemplazar:

```rust
                    host.texture_slot_recheck(
                        index,
                        write,
                        frame + again_in,
                        (at, len),
                        print,
                        0,
                        frame,
                        watch,
                    );
                    continue;
```

por:

```rust
                    crate::texture::relook::after_upload(
                        host, index, write, frame, again_in, (at, len), print, blank, watch, sealed,
                    );
                    continue;
```

Sitio **B** (en `Some((at, len)) => {`, después de `if blank { HEAP_TEXTURES_BLANK[0]… }`), mismo reemplazo del `host.texture_slot_recheck(…)` por:

```rust
                        crate::texture::relook::after_upload(
                            host, index, write, frame, again_in, (at, len), print, blank, watch, sealed,
                        );
```

Sitio **C** (bajo `// Whole and uploaded: looked at again (see above).`), mismo reemplazo:

```rust
                    crate::texture::relook::after_upload(
                        host, index, write, frame, again_in, (at, len), print, blank, watch, sealed,
                    );
```

**Con `Off`, `after_upload` llama a `texture_slot_recheck` con exactamente los argumentos de hoy.**

### 3.4 `watch.rs`: toda guarda devuelta avisa (solo con el switch)

Al final de `fn unguard(g: &Guards, blocks: &[usize])`, después del `for &block in blocks { … PROTECTED.clear(block); }` y antes del `#[cfg(feature = "diagnostics")]` del tally:

```rust
    // `VICTORY_NO_RELOOK_WATCHED`: a guard given back is told as a change
    // (`crate::texture::relook`). Who opens a block for a write tells of it
    // already (a fault, the kernel's writes, a mapping); a view of its pages
    // mapped elsewhere (`views_mapped`) or a read of the kernel's
    // (`reading`) did not, and the texture there was written from then on
    // with no fault.
    if crate::texture::relook::on() {
        tell_unguarded(blocks);
    }
```

Y la función, después de `unguard`:

```rust
/// Tells the texture pass of `blocks` given back their write access, as
/// runs ([`crate::descriptor::host::remapped_by`]). Locks one mutex of its
/// own: called with the guards held.
fn tell_unguarded(blocks: &[usize]) {
    let mut sorted = blocks.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let tell = |(first, last): (usize, usize)| {
        crate::descriptor::host::remapped_by(
            first * BLOCK,
            (last - first) * BLOCK,
            crate::texture::work::Origin::Unguard,
        );
    };
    let mut run: Option<(usize, usize)> = None;
    for block in sorted {
        match &mut run {
            Some((_, end)) if *end == block => *end += 1,
            _ => {
                if let Some(done) = run.replace((block, block + 1)) {
                    tell(done);
                }
            }
        }
    }
    if let Some(done) = run {
        tell(done);
    }
}
```

**Orden de locks [L]:**
- `remapped_by` toma `REMAPPED_BY` y después `REMAPPED`, cada uno solo y sin llamar a nada.
- Nadie toma las guardas teniendo `REMAPPED`: `texture_slots_remapped` hace `mem::take` y suelta.
- `remapped` ya se llama hoy con las guardas tomadas (`writing`, `card_wrote`). **No hay inversión.**

### 3.5 El invariante

**Enunciado:** si un slot sale de la escalera de re-miradas (`Plan::Audit`), entonces:
1. su memoria `[at, at+len)` estaba **sellada** antes de que se leyeran los bytes que se suben o comparan (`seal_texture`, antes de `compare_source`; la lectura para la subida ocurre después, al enviar);
2. seguía sellada al agendar (`still_sealed`).

Desde ese momento, todo cambio de esos bytes produce `changed_why(slot, …)` antes de que una pasada vuelva a leerlos:

| Forma de cambio | Por qué avisa con el sello puesto |
|---|---|
| CPU del título, por cualquier vista | Todas las vistas (≤64) tienen guarda: la primera escritura falla → `texture_write("cpu fault")`. Las páginas ya están en `OBSERVED` con `version != 0` (las registró `texture_stamp` **antes** de poner las guardas) → `content` → `written_slots`. El slot cuenta como "uploaded" (fuera de la cola o con `checked`) → due en el frame |
| Escrituras siguientes, con el bloque ya abierto | El slot ya es due por la primera. La pasada lo **vuelve a sellar antes de leer** (D7), así que lo escrito entre la falla y el sello entra en la lectura, y lo posterior vuelve a fallar |
| Vista nueva de las páginas (alias) | `views_mapped` → `unguard` → `tell_unguarded` → `remapped_by(Unguard)` sobre todos los bloques abiertos, incluida la dirección vieja (§3.4) |
| Kernel o DirectStorage | `kernel_writing` / `writing` → `remapped_by(File/Stream)`. DirectStorage por ventana propia → `stream_completed` (`remapped` + `"storage"`) |
| Re-mapeos | `title_memory_unmapping` / `remapped` → `title_memory_changed` → `remapped` |
| Tarjeta, escritura registrada | `WrittenSections::landed` → `"gpu"` (todas las vistas) y `card_wrote` → `remapped_by(Gpu)`. `BESIDE` hace que `still_sealed` dé falso en la próxima decisión |
| Lectura del kernel de páginas perezosas, `title_memory_freed` | `open` → `unguard` → `tell_unguarded` |
| Rangos `REMAPPED` descartados (>32.768 sin pasada) | **No avisa.** Lo cubre la auditoría (`+AUDIT_FRAMES`). Se verifica con "(0 dropped)" |
| **Tarjeta, escritura no registrada** | **No avisa.** Ver abajo |

**Qué slots siguen re-mirados con el switch (cómo se distinguen) [L]:**
1. **Memoria que no es de vistas** (memoria del título con write-watch del kernel): `texture_stamp` da `None`, así que `seal` da `None` → `AsBefore`. Conservan su camino `trusted` de hoy.
2. **Vistas no sellables:** páginas perezosas sin materializar, >64 vistas, bloques que `VirtualProtect` no protegió, bloques con `BESIDE` (la tarjeta escribió cerca) → `sealed = false` → `AsBefore`.
3. **Todo ceros** (`blank`): `AsBefore`, con `BLANK_RECHECK_FRAMES` como hoy. Es conservador: un relleno posterior por streaming también se avisaría.
4. **`again_in == 1`:** una mirada **acaba** de encontrar un cambio sin aviso → `AsBefore`.
5. **Direcciones en `UNTOLD_AT`:** texturas donde una mirada encontró un cambio sin aviso estando selladas → `AsBefore` el resto de la corrida.
6. Hoy ya no tienen re-mirada (sin cambio): las tabladas, las parciales (`partly`) y las subidas "ahead" sin `staged_memory`.

**Escrituras de la tarjeta que no registramos:**
- **No hay forma de saber a priori qué slot las recibe:** por definición no pasan por `placed_writes` ni `page_writes`.
- Hoy las atrapa la re-mirada a los 4 frames. Con `On(120)`, la primera vez quedarían viejas hasta la auditoría (≤151 frames), y desde ahí la dirección pasa a `UNTOLD_AT` y vuelve a re-mirarse.
- **Por eso el switch tiene `verify` y se exige `sealed_untold = 0` antes de usar `On`** (§4).
- Si `verify` muestra casos, las direcciones salen en el `warn`. Las opciones entonces son:
  - registrar esa escritura de la tarjeta (en `placed_writes` / `page_writes`);
  - o usar `On(4)`: misma latencia de la primera mirada que hoy, se ahorran solo las de 16/56/176/576.

**Qué no cambia:**
- Con `Off`, nada: `seal_texture` y `tell_unguarded` salen enseguida, y `after_upload` es el recheck de hoy.
- Con el switch, una textura sellada solo deja de leerse a ciegas. Toda subida sigue siendo la textura entera recién leída.
- **Calidad: sin pérdida** mientras el invariante valga; eso es lo que `verify` comprueba.

### 3.6 Riesgos

- **Más fallas de página:** con el sello, las escrituras de CPU del título sobre texturas que hoy no tienen guarda (las de la pasada) fallan una vez por bloque de 64 KiB por ciclo. **[I]** El volumen sería del orden de los slots `content` por frame. Se ve en:
  - `content` de `texture_why` (más slots);
  - en builds diag, `guard_faults` de la línea `copies`.
- **Más `compare` espurios:** `tell_unguarded` avisa también por aperturas que no escriben (lecturas perezosas del kernel). Se ve en `remap_unguard_mb` y en la columna de `compare` de `remapped`.
- **Costo de sellar:** `VirtualProtect` por bloque la primera vez. Es `seal_ms`.
- Un cambio sin aviso que no está en la tabla de §3.5: lo atrapan `verify` y la auditoría.

---

## 4. Verificación en juego

Mismas escenas que `pass0` (el arresto y la ciudad), release, ≥5 minutos cada una.

**Corrida 0: contadores, switch apagado**

```
VICTORY_QUEUE_STATS=1 VICTORY_ROOM_TIMING=sum VICTORY_STREAMED_REFRESH_MB=0
```

- **Coherencia** (en segundos lentos):
  - la suma de MB de miradas por motivo ≤ `looks_mb` de `texture_work`; debe ser igual, porque `fingerprint_blank` solo se llama en la pasada [L];
  - la suma de `compare` por motivo ≤ `compare_mb`;
  - la suma de subidas por motivo ≈ llamadas `stage` + `ahead` del ledger.
- **Cierra el cociente de `STRUCTURAL.md` §5:** procesado / (`written_mb` + `remap_mb`), y `remap_span_mb` / `remap_mb`.
- **Potencial de (b):** `relook` (slots y MB de miradas) frente a `fingerprint` del ledger. Si `relook` es <30 % de las miradas, (b) no vale y conviene (a) de `STRUCTURAL.md` §5.3.

**Corrida V: correctitud**

```
… + VICTORY_NO_RELOOK_WATCHED=verify
```

Debe dar:
- **`sealed_untold` = 0** en todos los segundos y ningún `warn` "a look found a sealed texture changed with nothing told". **Si aparece aunque sea uno, no se usa `On` hasta entender la vía**, por la dirección del `warn` con `VICTORY_TEXTURE_TRACE=<dirección>`, que imprime "texture content written" con el escritor.
- `… audit misses` de la línea `unified memory:` en 0, igual que hoy.
- "(0 dropped)" en `textures picked by index, the queue`.

Para estimar:
- `looked_sealed` / slots `relook` es la **fracción de re-miradas que `On` elimina** [M en esta corrida].
- `seal_ms`, y el aumento de `content` y `remap_unguard_mb` frente a la corrida 0, son el costo.

**Corrida B: rendimiento**

```
… + VICTORY_NO_RELOOK_WATCHED=1
```

| Debe bajar | Cuánto [I] (fórmula, con los datos de las corridas 0 y V) |
|---|---|
| Slots `relook` de `texture_why` y su MB de miradas | ≈ `looked_sealed`(V) menos `audits`(B) |
| `looks_mb` de `texture_work` (hoy 12,56 MB/frame [M]) | Lo mismo × 48 KiB |
| Fase `fingerprint` del ledger con `ROOM_TIMING=sum` (hoy 9,8 / 5,2 ms por pasada [M]) | Llamadas eliminadas × ~12,8 µs |
| `index_pass inline_ms` (hoy 38,6 [M]) y `lane_stood pass_ms` (hoy 15,24 [M]) | La baja de `fingerprint`, menos `seal_ms`, menos el aumento de las fases `compare`/`stage` por los avisos nuevos |
| `looks_same` de `picked_textures` | Proporcional |

| No debe aparecer o subir |
|---|
| `sealed_untold` > 0, o el `warn` |
| `looks_changed` de `picked_textures`: las auditorías que encuentran cambio cuentan ahí. Debe ser ≤ el de la corrida 0 |
| `… audit misses` > 0 en `unified memory:` |
| Texturas viejas a la vista. **Prueba concreta:** las mismas cámaras de la escena del arresto en 0 y B. Un cambio que hoy entra a los ≤4 frames por la re-mirada, en B entra **en el mismo frame** por el aviso, o a los ≤151 frames por la auditoría si el aviso faltara (eso lo descarta V) |

**Cómo usar `AUDIT_FRAMES` en la verificación:**
- **Es constante, sin variable.** Para la pasada, `VICTORY_NO_RELOOK_WATCHED=<n>` fija la primera auditoría.
- **Corrida de control agresiva:** `VICTORY_NO_RELOOK_WATCHED=4`. Audita cada slot sellado a los 4 frames (como la primera re-mirada de hoy) y después cada 400. `audits` alto y `sealed_untold` = 0 confirman el invariante con la misma latencia de detección que hoy.
- Para los refrescos al enviar (fuera de la pasada), la auditoría es la de siempre. Su resultado está en `… N audit misses` de la línea `unified memory:` (release) y en `texture_unguarded_changes` de `copies` (diag).

**Criterio para dejar `On` como recomendación (sigue apagado por defecto):**
- V con `sealed_untold` = 0 en las dos escenas;
- B con `lane_stood pass_ms` menor que en 0 por más del ruido entre corridas: ~1 ms en los lentos [I];
- ningún contador de la tabla "no debe" moviéndose.

---

## 5. Archivos tocados

| Archivo | Cambio |
|---|---|
| `crates/victory-gpu/src/texture/work.rs` | `Why`, `Origin`, `Slot`, `uploaded`, `page_copies`, `mapping_origin`, `remap`, `remap_total`; atribución en `add`; línea `texture_why`; 2 tests |
| `crates/victory-gpu/src/texture/relook.rs` (nuevo) | `Mode`, `mode`, `on`, `seal_texture`, `seal`, `still_sealed`, `plan`, `after_upload`, `looked`, `audit_again`, `untold`, `take`; 2 tests |
| `crates/victory-gpu/src/texture.rs` | `pub(crate) mod relook;`, `pub(crate) const AUDIT_FRAMES` |
| `crates/victory-gpu/src/descriptor/host.rs` | `Waiting.why` y `.sealed`; `changed_why`, `seal`, `why`; `later`/`partly`/`recheck` ponen motivo; `texture_slot_why`/`_seal`/`_audit`; `remapped_by` + `REMAPPED_BY`; `remap_bytes`; motivos en `texture_slots_remapped` y `written_slots`; 1 test |
| `crates/victory-gpu/src/watch.rs` | Origen en `writing` / `kernel_writing` / `card_wrote`; `tell_unguarded` en `unguard` |
| `crates/victory-gpu/src/queue.rs` | `page_copies(planned)` |
| `crates/victory-gpu/src/draw.rs` | D1–D8 en `heap_textures` |

Mensaje de commit sugerido:

> texture: VICTORY_QUEUE_STATS adds stats: texture_why (why each slot the pass takes is due, what it looked at, compared and uploaded for it; bytes mapped or written under textures by who did it); VICTORY_NO_RELOOK_WATCHED (off; verify, 1, or a frame count) audits textures picked by index whose memory was sealed when read instead of looking at them again, and has a guard given back tell the pass
