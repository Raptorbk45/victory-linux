# I1-COVERAGE: por qué I-1 cubre tan poco

Base: `.scratch/victory-xmem` HEAD `3c5f240`. Logs: `/tmp/game-run-i1-all.log` y `/tmp/game-run-base.log`. Script de agregado: `/tmp/opencode/cov.py <log>` (segundos con `draws>800` y `texture_mb>10`). Solo lectura.

## Resumen
- I-1 **sí crea** las texturas, pero **las suelta enseguida y para siempre**. Totales del log: `made` 6.168, `gone_freed` 5.816 (94 %), `released` 5.824, todos los `refused_*` en 0 y `later` en 0.
- **Quién las suelta:** `watch::title_memory_changed`, que corre en **cada** mapeo o desmapeo de memoria del título (`XMemMapPhysicalPages`, `CopyPageMappingsBatchX` aplicadas, desmapeos), llama a `inplace::title_memory_freeing`, que llama a `tex_borrowed::let_go(…, Gone::Freed)`. Es el ciclo normal del streaming, no una liberación.
- **Por qué es para siempre:** `let_go` reemplaza la entrada por `Made::Refused`. Esa clave (dirección, desc) no vuelve a ir en su lugar y queda en la copia host: pasada, refresco y detile, como antes.
- **El orden del streaming lo agrava.** Primero se escribe el descriptor (la textura nace en su lugar) y después llegan las páginas por re-mapeo, que la matan. Las que sobreviven son las estáticas, que la pasada tampoco tocaba. Por eso `covered_mb` es 1,6 y el modo 10 BC detilado no se mueve: **8,20 MB/frame contra 8,25 en la base**.
- **Y empeora un poco:** al soltar, `let_go` llama a `remapped_by(start, len, Gpu)` sobre **toda** la textura. Eso hace vencer sus slots y sube `remap_gpu_mb` de **0,11 a 14,0 MB/frame**: `remap_mb` pasa de 24 a 43 y `inline_ms` de 34,0 a 35,7.

---

## 1. Caminos de creación que no pasan por los ganchos de I-1
I-1 cubre **solo** `View::Placed(false, …)`: descriptores que el título escribe en memoria con la dirección de la textura. VIctory los traduce en `descriptor/host.rs` (`note_buffer`, `make_descriptor` → `in_place_srv`, `placed_texture`, `later`), y `resource::texture_at` e `in_existing_heap` son sus dos salidas a la copia host.

| Camino | Cómo lo representa VIctory | ¿Lo ve I-1? |
|---|---|---|
| Descriptor con dirección en un heap de descriptores del título (bindless, tablas) | `View::Placed` → `texture_at(address, desc)` (copia host por dirección) | **Sí**, salvo que esa clave ya esté `Refused` |
| Texturas objeto: `CreatePlacedResource` (`resource.rs` `create_placed`), `CreateCommittedResource` (`create_committed*`) y `CreateReservedResource` (`host_texture_as(…, reserved=true)`, que los tiles dan nivel por nivel en `crate::tiles`) | `Resource` con `Backing::{Placed, Committed, Address, Viewed}`; las vistas son `View::Shader(this, desc)` → `in_existing_heap` → `hosted_for(this)` | **No.** La rama `View::Shader(r, _)` de `in_existing_heap` y de `note_buffer` no pregunta por I-1 |
| `CopyPageMappings` / `XMemMapPhysicalPages` | **No crean texturas:** cambian qué páginas físicas hay detrás de direcciones del título. Llegan como `descriptor::host::remapped_by(…, PageCopy/Xmem)` y `watch::title_memory_remapped`/`unmapping`. Las texturas que llenan son **las mismas** `View::Placed` de arriba | Las ve, y es justamente lo que **las mata** (punto 3) |
| Recursos reservados del título (tiled) | Copia host reservada (`CreateReservedResource` del host más `tiles`). No es "placed" sobre un heap de tiles, y `texture_at` no los ve | No |

**Peso relativo:**
- Escrituras de slots acumuladas al final de la corrida: **424.455 placed** contra **12.592 de objetos** (línea `texture slots written so far`). El grueso de los slots son `View::Placed`.
- Los bytes no se pueden separar con los contadores actuales; el contador de §4 C3 los separa.
- **El camino de objetos no explica los 8,2 MB/frame:** el churn del punto 3 alcanza para explicar todo.

## 2. Cuánto modo 10 BC siguió pasando por la pasada
Segundos pesados: base n=23, I-1 n=15. MB por frame:

| | base | I-1 |
|---|---|---|
| `texture_modes` 10/bc/1/2d | 8,25 | **8,20** |
| `texture_modes` 5/bc/1/2d | 8,82 | 9,37 |
| `texture_modes` 10/raw | 0,53 | 0,83 |
| `texture_why` `view` up_mb | 9,81 | 8,51 |
| `texture_why` `remapped` up_mb | 8,05 | **9,84** |
| `texture_why` `content` / `relook` / `backoff` up_mb | 0,21 / 0,48 / 0,11 | 0,41 / 0,50 / 0,29 |
| `remap_mb` (bytes en texturas de slots vencidos) | 24,1 | **43,1** |
| `remap_copy_mb` (CopyPageMappings) | 19,7 | 24,4 |
| `remap_gpu_mb` | 0,11 | **14,0** |
| `texture_work refresh_alone_mb` | — | 19,2 |
| `index_pass inline_ms` | 34,0 | 35,7 |
| `tex_in_place covered_mb` | — | 1,6 |

- `texture_why` no está partido por modo. Si se reparte el modo 10 BC (44 % de lo detilado) según los motivos, quedan **~3,7 MB/frame por `view`** (primera vista, o vista nueva de una clave ya `Refused`) y **~4,3 MB/frame por `remapped`** (páginas que llegan por streaming). `content`, `relook` y `backoff` suman menos de 0,5.
- El salto de `remap_gpu_mb` es el `remapped_by(…, Gpu)` que hace `tex_in_place::let_go` al soltar.
- El modo 5 subió levemente (8,8 → 9,4) por el mismo exceso de slots vencidos.

## 3. `gone_freed ≈ released ≈ 73/s`: sí, es churn
Cadena, en orden:
1. `watch::title_memory_remapped(at, len)` o `title_memory_unmapping(at, len)` (cada mapeo del runtime o del título) llama a `title_memory_changed`.
2. Primero, `descriptor::host::remapped(at, len)` → `remapped_by` → `tex_borrowed::told` → `covered()`: cuenta `covered_mb` **mientras la textura todavía vive**.
3. Después, `inplace::title_memory_freeing(at, len)` → `tex_borrowed::let_go(at, len, Freed)`.
4. `tex_in_place::let_go`:
   - la entrada pasa a `Made::Refused`, y se hace `unlive` y `retire` (de ahí `released`);
   - además, `remapped_by(s, l, Gpu)` sobre la textura entera.
5. La próxima vista de esa clave da `resource()` → `Refused` → `None`. `placed_texture` → `texture_at` → copia host → la pasada la detila (`view` o `remapped`).

**¿Hace falta soltarla?** No, ni por corrección ni por seguridad:
- La imagen está ligada al **heap espejo** (`um::heap_at`), que según `um.rs` está "mapped whole when made and stays while the process lives (zeros or the title's pages)".
- Un re-mapeo cambia las PTE del espejo a las páginas nuevas (`radv_amdgpu_um_show`); un desmapeo las deja en la página anterior o en el bloque de ceros (`REPLACE`). La imagen **ya muestra** el contenido nuevo, igual que la consola.
- El único `VA_OP_CLEAR` sobre el espejo (`radv_amdgpu_um_blank`) corre con `audit`, que I-1 ya rechaza.
- `title_memory_freeing` documenta que es "for the runtime to call before the title's own VirtualFree once it takes that call over". Hoy **no** hay ese llamador: solo `watch.rs:2983`, desde `title_memory_changed`. Es decir, hoy `Freed` significa siempre "re-mapeo".

## 4. Cambio propuesto (dentro del mismo switch, pasos chicos)
### C1: un re-mapeo no suelta texturas prestadas
`inplace.rs` `title_memory_freeing`: quitar la línea
```rust
    crate::tex_borrowed::let_go(at as u64, len as u64, crate::tex_in_place::Gone::Freed);
```
y poner en su lugar:
```rust
    #[cfg(windows)]
    crate::tex_borrowed::remapped(at as u64, len as u64);
```
En `tex_borrowed.rs`:
```rust
/// Title memory shows other pages: images over the mirror already show
/// them (counted), permuted ones are permuted again. Nothing is let go.
pub(crate) fn remapped(start: u64, len: u64) {
    crate::tex_in_place::kept(start, len);
    crate::tex_permute::dirty(start, start.saturating_add(len));
}
```
En `tex_in_place.rs`, un contador `KEPT` (texturas vivas que tocó un re-mapeo) para la línea de stats:
```rust
pub(crate) fn kept(start: u64, len: u64) {
    if !any() || crate::queuestats::level() == 0 {
        return;
    }
    let end = start.saturating_add(len);
    let n = LIVE.lock().unwrap_or_else(|e| e.into_inner()).range(..end).filter(|&(_, &e)| e > start).count();
    KEPT.fetch_add(n as u64, Relaxed);
}
```
- `line()` suma `kept_remapped = KEPT.swap(0, Relaxed)`.
- Con esto, `gone_freed` debería quedar en 0. La variante `Gone::Freed` queda reservada para cuando exista el gancho de `VirtualFree`.
- Esto es lo mismo que F2 de `I2-CRASH.md`, pero para I-1. Si se implementan juntos, el llamado a `tex_permute::dirty` ya cubre F2 por el lado `Freed`.

### C2: `let_go` de I-1 no hace vencer la textura entera
En `tex_in_place::let_go`, el `remapped_by(s, l, Gpu)` final se limita al rango que de verdad cambió, `[start, end) ∩ [s, s+l)`. Y se hace con el origen que corresponde (`Origin::Unguard`, que no vuelve a entrar a `let_go`), no con `Gpu`. Así se corta la cascada `Freed → Gpu → Landed` y el inflado de `remap_gpu_mb`.

### C3: medir lo que falta (diag barato)
En `texture.rs` `detile`, después de `work::add_mode(…)`:
```rust
if desc.swizzle.0 == 10 && desc.block > 1 && self.layout.slices == 1 {
    crate::tex_in_place::missed(self.memory as u64, tiled.len() as u64);
}
```
`tex_in_place::missed` clasifica por dirección:
- `missed_refused_mb`: hay una entrada `Refused` en esa dirección. Para eso, `let_go` y `give_up` anotan `start` en un `REFUSED_AT: Mutex<BTreeSet<u64>>`.
- `missed_live_mb`: hay una textura viva. No debería pasar; si pasa, un slot la está esquivando.
- `missed_unseen_mb`: nunca se pidió en su lugar. Son texturas objeto (`View::Shader`) o claves que `candidate` no acepta.

Se agregan a la línea `stats: tex_in_place`. **Este paso dice cuánto aporta el camino de objetos**, si hay que hacer después un C4 (I-1 para `View::Shader` en `in_existing_heap`, que usa `Resource::backing` para la dirección).

### Contadores que confirman el arreglo (corrida 3 repetida)
`set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=all VICTORY_TEX_IN_PLACE_MAX=0 2>&1 | tee /tmp/game-run-i1-all-kept.log; kern "$S"`, y después `python3 /tmp/opencode/cov.py /tmp/game-run-base.log /tmp/game-run-i1-all-kept.log`.

| Contador (segundos pesados) | Antes | Esperado |
|---|---|---|
| `gone_freed`, `released` | 73/s | ~0 (solo el barrido de ociosas) |
| `kept_remapped` | — | > 0 en las ráfagas |
| `live` | ~1.186 | crece y se estabiliza (el barrido `let_go_idle` la acota) |
| `covered_mb` | 1,6 | **hacia ~8–10 MB/frame** |
| `texture_modes` 10/bc/1/2d | 8,20 | **< 1** (lo que quede debería aparecer como `missed_unseen_mb`) |
| `remap_gpu_mb` | 14,0 | ~0,1 (como la base) |
| `index_pass inline_ms`, `lane_stood pass_ms` | 35,7 / 12,9 | por debajo de la base, en proporción al modo 10 BC que sale (~40 %) |
| `in_place_copied`, `kern` | 0 / limpio | igual |

**En pantalla:** texturas que entran por streaming se ven con el contenido nuevo sin demora. Durante la llegada de páginas puede verse un instante de ceros (negro) o de contenido anterior: es la semántica `keep`. Si se ven texturas que se quedan viejas, hay re-mapeos que no pasan por `title_memory_changed`, y ese sería un hallazgo para anotar.
