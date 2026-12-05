# I2-CRASH: fallo de página y pérdida del dispositivo en la corrida 5 (I-2 todos)

Base: `.scratch/victory-xmem` HEAD `3c5f240`. Log: `runs/github-ideas/game-run-i2-all.log`. Solo lectura: no se compiló ni se corrió nada.

## Resumen
- **Qué se leyó:** la dirección `0x8022c317xxxx` **no es del espejo UM** ni de lo que lee el compute de permutación. Es memoria normal de RADV, un BO pedido después de reservar el espejo.
- **Causa más probable:** el descriptor de un slot sigue apuntando a la imagen `4KB_D` de una textura ya retirada. La imagen está prestada y no retiene su heap, así que, cuando cae el heap, la próxima lectura de ese slot (un muestreo, cliente TCP, RW=0) va a un VA sin PTE.
- **Por qué I-1 no falla:** el mismo descriptor colgado de I-1 apunta al espejo UM, que nunca se desmapea. Por eso la corrida 3 salió limpia.
- **Qué lo vuelve probable:** la frecuencia de retiros. Cada re-mapeo del título (`title_memory_changed` → `title_memory_freeing`) suelta las texturas permutadas que toca: 3.567 liberadas en ~40 s, con picos de 1.259/s.
- **`full` = 300–1.000/s:** no es un bug de conteo. `FULL_EVERY=240` se mide en `frame::current`, que durante la carga avanza 500–1.000 por segundo (la corrida nunca salió de la carga: `fps` 260–980). Así, todas las texturas vencen en cada `tick()` y solo las frena el presupuesto de 64 MiB/s.
- **`card_mb=1558`:** crece sin tope en MB. `_MAX=0` deja la cantidad sin límite y no hay límite de bytes. No causa el fallo (la presión de VRAM desaloja a GTT, no deja PTE inválidas), pero hay que acotarlo.

---

## 1. ¿De quién es `0x8022c3170000`?
VA canónica de 48 bits: `0xffff8022c3170000`. RADV pide **todos** sus BO con `AMDGPU_VA_RANGE_HIGH` (`radv_amdgpu_bo.c:1908/1989` en `mesa-inplace`), y el arena del espejo también va en ese rango (`patches/mesa.patch` ~l.711).

**Espejo UM (lo que lee el compute por `um::gpu_at`):**
- Log l.161: `base=0x400000 … gpu=0xffff800170400000`, es decir, `arena_va = 0x8001_7040_0000` para `SPACE.0 = 0x40_0000`.
- El arena se reserva entero de una vez (`radv_amdgpu_um_arena_window`): `space_end − space_start + PAD` = `0x20_0000_0000 − 0x40_0000 + 4 KiB`.
- **Fin del arena:** `0x8021_7000_1000`.
- La falla cae `0x1_5317_0000` (~5,3 GiB) **por encima** de ese fin. Por lo tanto **no es el espejo**: no son lecturas de `gpu_at`, ni del SRV raíz del compute, ni de I-1.
- Las demás memorias "nuestras" del log (`0x2008000000`, `0x2026000000`, `0xba0600000`…) son direcciones de CPU dentro o encima del espacio del título, no VA de GPU.

**Conclusión:** es un BO común (heap D3D12, recurso comprometido, etc.) asignado después del arena, con la PTE ya borrada.

**`PERMISSION_FAULTS=3, MAPPING_ERROR=0, RW=0, CLIENT_ID=TCP`:**
- Es la firma de leer un VA cuya PTE quedó sin bit *valid*, como pasa tras `AMDGPU_VA_OP_CLEAR` o la liberación de un BO.
- No es PRT: una página PRT lee ceros sin fallar (sonda HOLE-PRT, fase 3).
- Tampoco es el bloque de ceros del espejo: es una PTE válida (`radv_amdgpu_um_mirror_zero`, `VA_OP_REPLACE`).
- El único `VA_OP_CLEAR` sobre el espejo (`radv_amdgpu_um_blank`) corre solo con `um->audit`, que `on()` ya rechaza. `arena_drop` limpia el arena solamente.
- TCP con RW=0 es una lectura de textura o buffer desde un shader. Las tres páginas consecutivas (`…170000/171000/172000`) encajan con un muestreo que recorre una imagen.

## 2. Por qué es la vida útil del heap permutado
Cadena en `3c5f240`:
1. **`tex_permute::make` arma la textura:**
   - un `ID3D12Heap` propio;
   - un buffer colocado encima, que en vkd3d-proton **sí** retiene el heap (`resource.c:4684` `d3d12_heap_incref(object->heap = heap)`);
   - una imagen **prestada** (`CreateResourceFromBorrowedHandle` → `d3d12_resource_create_borrowed`, `resource.c:4337`), que **no** retiene ningún heap.
2. **El slot retiene solo la imagen.** `descriptor/host.rs` `in_place_srv` escribe la SRV y devuelve `Some(Some(texture))`: el `Kept` del slot tiene una referencia COM a la imagen, nada más.
3. **`tex_permute::retire`:**
   - `host::retire(Owned(image, vk_image))`: tras `BURY_LAG` = 128 envíos suelta la COM y **destruye el `VkImage`**;
   - `host::retire_resource(buffer)`: tras el mismo plazo suelta el buffer y, con él, **la última referencia al heap**;
   - el `Arc<Image>` cae en el acto, y con él la referencia propia al heap.
   - Resultado: unos 128 envíos después de cada retiro, **la memoria del heap se libera aunque haya slots que todavía muestran la imagen**.
4. **Qué slots siguen mostrándola.** `let_go` no toca los descriptores. Solo llama a `remapped_by(start, len, Gpu)`, que marca vencidos los slots que **están en `spans`**. Quedan afuera:
   - los slots que lee una tabla (`note_buffer`: `!self.tabled_lately(index…)` → sin span, "no pass looks at it");
   - los que vencen pero cuya rehechura queda esperando la copia host (`later`). Mientras tanto el slot conserva la SRV vieja.
   - Si el título no reescribe ese descriptor (heaps bindless estáticos), el slot apunta para siempre a una imagen cuya memoria ya no existe. El siguiente draw que la muestrea dispara el fallo.
5. **I-1 hace exactamente lo mismo** (`Owned` destruye el `VkImage` con slots vivos), pero la imagen está ligada al **heap espejo**, mapeado entero mientras viva el proceso. El descriptor colgado lee memoria válida y no falla. La diferencia entre las corridas 3 y 5 es solo esa.

**Volumen de retiros (sumas del log):** `made` 11.213, `released` 3.567, `gone_freed` 1.357, `gone_landed` 1.740; `gone_copy`, `gone_target` y `gone_uav` en 0.
- `gone_freed` viene de `watch::title_memory_changed` → `inplace::title_memory_freeing` → `tex_borrowed::let_go(…, Freed)`, que se llama en **cada mapeo o desmapeo** de memoria del título: es streaming normal, no una liberación.
- `gone_landed` es en buena parte una **cascada**: el `let_go(Freed)` de `tex_permute` llama a `remapped_by(s, l, Gpu)` sobre la textura entera, y `remapped_by` con origen `Gpu` vuelve a llamar a `tex_borrowed::let_go(…, Landed)` sobre otras entradas en las mismas direcciones (otro `desc` o un alias).

**Hipótesis descartadas, con el código:**
- **El compute lee páginas del título sin mapear:** no. Lee por `gpu_at`, que exige `covers()` y un `MIRROR_GPU` distinto de 0. El espejo no tiene huecos fuera del modo audit, y además la dirección cae fuera del espejo.
- **`full` recorre lo no residente:** lo hace, pero sobre el espejo, que es seguro (ceros o página vieja).
- **El compute escribe en un heap liberado:** el UAV sería RW=1. Y los trabajos encolados guardan `Arc<Image>`, mientras que `record` hace `host.keep` del buffer, que retiene el heap.
- **Error de cotas del shader:** `limit` y el `assert` de `enqueue` están bien, y el destino es un UAV (RW=1).

**Qué falta para cerrarlo del todo:** la dirección exacta del heap. El paso F0 la hace visible.

## 3. `full`, `made` y `card_mb`
- `tick()` corre una vez por segundo. `due` incluye toda entrada con `now − whole ≥ 240`, con `now = frame::current()`.
  - Con `fps` de carga entre 450 y 980, 240 unidades son menos de 0,5 s: **todas** vencen en cada tick.
  - Solo las corta `FULL_BYTES_A_CALL` (64 MiB). Como el promedio por textura es de ~0,2 MB, salen cientos por segundo; los MB por frame encajan: `mb=0.07 × 947 fps ≈ 66 MB/s`.
  - En juego, a 17 fps, serían ~5–7 s. La unidad es el problema, no el código.
  - Además permuta texturas que nadie muestra (no mira `used`).
- `made=2839/s`, `live=7703`, `card_mb=1558`: sin tope de bytes y un heap (BO) por textura. Más de 7.000 BO pesan en cada envío y en la VRAM. Las liberadas por re-mapeo vuelven a crearse con otra clave.

---

## 4. Spec de corrección (pasos chicos, cada uno compila solo)

### F0: diagnóstico de direcciones
En `tex_permute.rs`:
- un `fn trace() -> bool` con `VICTORY_TEX_PERMUTE_TRACE=1`;
- en `make`, después de crear el buffer, `let va = unsafe { buffer.GetGPUVirtualAddress() };` (el buffer cubre el heap desde el offset 0, así que `[va, va + bytes)` **es** el rango del heap);
- un campo nuevo `va: u64` en `Image`;
- con `trace()`, `tracing::info!(target: "victory_gpu::tex_permute", address, va = format_args!("{va:#x}"), bytes, "permuted heap made")`;
- el mismo log con `"permuted heap freed"` en el `Drop` de F1.

Con un fallo, `grep` de la dirección del kernel contra esos rangos dice si fue un heap permutado y si ya estaba liberado.

### F1: el heap vive mientras alguien muestre la imagen (cementerio)
1. **`Image` libera en orden.** El campo `image: ID3D12Resource` pasa a `image: Option<ID3D12Resource>`, con un accesor `fn image(&self) -> &ID3D12Resource`. Se agrega:
```rust
impl Drop for Image {
    fn drop(&mut self) {
        drop(self.image.take());
        if let Some(vk) = b::vk() {
            // SAFETY: ours; no slot, list or job names it (see `sweep`).
            unsafe { (vk.destroy_image)(vk.device, self.vk_image, std::ptr::null()) };
        }
        // `buffer` and `_heap` drop after this: the memory goes last.
    }
}
```
2. **`retire(e)` deja de llamar a `host::retire` y a `retire_resource`.** Ahora hace `GRAVE.lock().push(e.shared)` y `GRAVE_BYTES += len`, con `static GRAVE: Mutex<Vec<Arc<Image>>>`.
3. **`fn sweep()`**, llamado al principio de `tick()` y de `let_go_idle()`:
```rust
fn sweep() {
    let ready: Vec<Arc<Image>> = {
        let mut grave = GRAVE.lock().unwrap_or_else(|e| e.into_inner());
        let (ready, keep) = std::mem::take(&mut *grave)
            .into_iter()
            .partition(|i| Arc::strong_count(i) == 1 && b::refs(i.image()) == 1);
        *grave = keep;
        ready
    };
    for i in ready {
        GRAVE_BYTES.fetch_sub(i.len, Relaxed);
        RELEASED.fetch_add(1, Relaxed);
        crate::host::retire(i); // BURY_LAG after the newest submission
    }
}
```
   - `refs == 1` significa que solo queda la referencia del `Arc`: ningún slot (`Kept`) ni lista (`host.keep`) la nombra.
   - `strong_count == 1` significa que ningún trabajo encolado la tiene.
   - `host::retire` agrega el atraso de envíos para lo ya enviado.
4. **Las mismas reglas para `give_up` y `let_go_idle`:** pasan por `retire` y, por lo tanto, por el cementerio.
5. **`Owned` deja de usarse en `tex_permute`;** I-1 lo sigue usando.
6. **`record` saltea trabajos de imágenes muertas:** un `dead: AtomicBool` en `Image` que `retire` pone en `true`.

**Invariante nueva:** la memoria de un heap permutado se libera solo cuando no hay ninguna referencia COM a su imagen fuera de la nuestra, y además pasó `BURY_LAG`.

**Costo:** los heaps de slots que nunca se reescriben quedan en el cementerio. Se ve en `grave` y `grave_mb` (F4).

### F2: un re-mapeo no suelta la textura, la vuelve a permutar
En `tex_permute::let_go`, al principio:
```rust
if matches!(why, Gone::Freed | Gone::Landed) {
    // Title memory is read through the mirror, which follows the title's
    // mapping (an unmapped page shows zeros or the page it had): what
    // changed is permuted again, nothing is let go.
    dirty(start, start.saturating_add(len));
    REPERMUTED.fetch_add(1, Relaxed);
    return;
}
```
- Esto saca a `gone_freed` y `gone_landed` (más de 3.000 retiros en la corrida) y corta la cascada de `remapped_by(Gpu)`.
- Siguen soltando (al cementerio): `Copy`, `Target` y `Uav`, que tienen escritores de GPU con su propia representación.
- Por qué es seguro: el compute **solo** lee por `gpu_at`, dentro del arena espejo. Las páginas sin título son PTE válidas al bloque de ceros (`radv_amdgpu_um_mirror_zero`, REPLACE).
- `I1-COVERAGE.md` propone el mismo cambio para I-1, por el lado de la cobertura.

### F3: re-permutación completa por tiempo, solo de lo que se usa, y más chica
- **Por tiempo.** `full_every()` pasa a medirse en **segundos de reloj**: nueva variable `VICTORY_TEX_PERMUTE_FULL_SECONDS`, por defecto 8, donde 0 = nunca. `VICTORY_TEX_PERMUTE_FULL_EVERY=0` se sigue aceptando como "nunca".
  - `Entry::whole` guarda `crate::clock::now_ms()`, o un `Instant` en un `Mutex`.
  - **No** usar `frame::current()`: en la carga avanza ~1.000/s.
- **Solo lo que se usa.** En `tick()`, una entrada entra en la lista solo si además `frame::current() − e.used ≤ 2 × IDLE_FRAMES`.
- **Más chica.** `FULL_BYTES_A_CALL` baja a 16 MiB, más un tope de 256 texturas por llamada.
- **Orden.** Recorrer por `whole` ascendente (las más viejas primero), no en el orden del `HashMap`.

### F4: topes de memoria y líneas nuevas
- **`VICTORY_TEX_PERMUTE_MAX_MB`** (por defecto 512, 0 = sin tope): en `resource()`, si `BYTES + GRAVE_BYTES + len > tope`, va a `over_cap` y la textura no se crea. Queda la copia host, como hoy.
- **Campos nuevos en `stats: tex_permute`:** `grave`, `grave_mb`, `repermuted` y `full_mb`.

### F5 (opcional, después): sub-asignación
Un heap de 64 MiB con varias texturas (patrón `card_pool.rs`) para no tener miles de BO. Requiere que el cementerio cuente por bloque. Fuera del alcance mínimo.

**Aceptación de cada paso:** `./build.sh` y `PROFILE=diag ./build.sh` con 0 warnings.

---

## 5. Pruebas
### Sonda aislada de la firma (opcional, provoca un reset a propósito)
`tools/probes/inplace/uaf.c`, en Vulkan puro como las otras sondas, con el ICD `mesa-inplace-inst`:
1. Crea un `VkDeviceMemory` de 1 MiB en VRAM, una imagen BC1 de 512×512 ligada a esa memoria, su vista y un compute que la muestrea a un SSBO. Imprime la VA (vía un buffer con `bufferDeviceAddress` en la misma memoria).
2. Despacha y espera: OK.
3. `vkFreeMemory`, sin destruir ni la vista ni el descriptor.
4. Despacha otra vez con el mismo descriptor.
5. Esperado en `journalctl -k`: fallo TCP con `PERMISSION_FAULTS: 0x3`, `MAPPING_ERROR: 0`, `RW: 0`, en la VA impresa. Eso confirma que la firma de la corrida 5 corresponde a "BO liberado con descriptor vivo".

Correrla sola, sin el juego abierto: el driver se resetea, igual que en las sondas anteriores. Si se prefiere no arriesgar otro reset, saltearla: F0 da la misma evidencia en el juego.

### Corridas (fish; misma preparación que en `SPEC-I2.md`: `$COMMON` y `kern`)
| # | Nombre | Comando | Éxito |
|---|---|---|---|
| A | i2-bc1-fixed | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=bc1 VICTORY_TEX_PERMUTE_MAX=256 VICTORY_TEX_PERMUTE_TRACE=1 2>&1 \| tee /tmp/game-run-i2-bc1-fixed.log; kern "$S"` | `kernel: limpio`; `gone_freed=0`, `gone_landed=0`; `repermuted>0`; `grave` estable (no crece sin parar); `full` ≤ live/8 por segundo; `host_copied=0` |
| B | i2-all-fixed | `set S (date '+%F %T'); ./run.sh play $COMMON VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=all VICTORY_TEX_PERMUTE_MAX=0 VICTORY_TEX_PERMUTE_MAX_MB=512 VICTORY_TEX_PERMUTE_TRACE=1 2>&1 \| tee /tmp/game-run-i2-all-fixed.log; kern "$S"` | Lo mismo, y pasar la carga y 3 min de juego; `card_mb+grave_mb ≤ 512`; `over_cap` > 0 solo si se llega al tope |

**Si hay otro fallo:** tomar la dirección de `kern` y buscarla así:
```fish
grep -E 'permuted heap (made|freed)' /tmp/game-run-i2-all-fixed.log | python3 -c "
import sys,re; a=0x<DIR>
for l in sys.stdin:
    m=re.search(r'va=(0x[0-9a-f]+).*bytes=(\d+)',l)
    if m and int(m[1],16)<=a<int(m[1],16)+int(m[2]): print(l.strip())"
```
(reemplazar `<DIR>` por la dirección del kernel, sin `0x`).
- **Una línea `freed`:** es otro camino que todavía guarda la imagen (revisar copias de descriptores a heaps visibles al shader).
- **Ninguna línea:** el fallo es ajeno a I-2.
