# Plan de integración: texturas del título en su lugar (modo 10) y por permutación en GPU (modo 5)

Solo lectura. Repo `.scratch/victory-xmem`, rama `sync-upstream`, HEAD `4059110`.

Bases medidas (`tools/probes/inplace/results-2026-12-04-phase3.txt`):
- S10F con elementos de 8 y 16 B: OK.
- S10BC BC1/BC3/BC7, bytes y decodificación con `64KB_D` forzado: OK, incluida la cola de mips.
- S5P (`4KB_S → 4KB_D` en GPU desde GTT): OK, a 13–14 GB/s (unos 2,5 ms por 34 MB).
- HOLE-PRT: una página sparse sin ligar lee ceros.
- Regla dura: **una textura en su lugar nunca sobre VA sin mapear.** Una lectura fuera de lo mapeado ya provocó dos resets del ring.

Reparto medido en `texture_modes` (segundos pesados): modo 10 BC 46–48 %, modo 5 BC 47–50 %, raw 3–5 %.

Etiquetas: **[L]** leído en código (con archivo y línea), **[I]** inferencia, **[M]** medido.

Todo va **apagado por defecto** y en fases chicas. Cada fase tiene su interruptor, contadores y un experimento acotado con criterio de aceptación.

---

## 0. Hechos del código que condicionan el diseño

### 0.1 La regla "nunca sin mapear" ya se cumple por construcción en el espejo UM [L]
En `patches/mesa.patch`, para la memoria sobre la que se ligaría la imagen (el heap espejo de `um::mirror_piece`):
- **Al crear el espejo**, todo su rango más el relleno queda mapeado al BO de ceros:
  - en la arena: `radv_amdgpu_um_arena_fill` hace `mirror_zero(..., AMDGPU_VA_OP_MAP)` sobre el chunk + `PAD` y después escribe los alias (`mesa.patch:680-697`, llamado desde `:1615`);
  - fuera de la arena: `mirror_zero(..., MAP)` sobre `size + PAD` (`:1626`).
- **Con `keep` (siempre activo: `um->keep = true`, `:356`) y sin `RADV_VUM_AUDIT=1`:**
  - `unalias` solo cuenta (`if (um->keep && !um->audit) um->counts[2]++`, `:1492-1493`): el VA sigue mostrando la última página (contenido viejo, no un hueco);
  - un alias oculto (`card = false`) tampoco limpia nada (`radv_amdgpu_um_sync_range`, `:902-912`, solo `audit` llama a `um_blank`).
- **Si se libera el BO de una página**, `radv_amdgpu_um_bo_gone` reemplaza su rango por el BO de ceros (`mirrors_update(..., NULL, 0)` → `um_write` → `mirror_zero(..., REPLACE)`, `:614-620`, `:1539`).
- **Solo dejan VA sin PTE (`CLEAR`):**
  - `um_blank`, que solo corre con `audit` (`:864-880`);
  - `arena_drop` cuando **se destruye el espejo** (`:1677-1678`). VIctory no suelta espejos: `um.rs` guarda `state.mirrors` y `MIRROR_HEAP` durante todo el proceso.
- **Consecuencia:** mientras exista el heap espejo y `RADV_VUM_AUDIT` no esté en `1`, cualquier VA del espejo lee una página real o ceros. La integración tiene que **exigir** esas dos condiciones (§1.6).
- El costo es semántico: una textura sobre páginas que el título desmapeó muestra **contenido viejo**, no ceros como el PRT de la consola. Es un riesgo visual, no de fallo de página.

### 0.2 Caches y orden [L]
- Cada submit de RADV empieza con un preámbulo que invalida `ICACHE|SMEM|VMEM|L2` (`deps/mesa/src/amd/vulkan/radv_queue.c:1076-1089`). Lo que la CPU del título escribió **antes** del submit que lee la textura se ve sin hacer nada.
- Los re-mapeos (`Job::Map`) ya van en el orden de la línea, con el mismo mecanismo que hoy usan los buffers del título en su lugar (`inplace.rs`). Las texturas en su lugar heredan esa semántica, no agregan una nueva.

### 0.3 vkd3d [L]
- `ID3D12DXVKInteropDevice3::GetVulkanHeapInfo` y `ID3D12DeviceExt1::CreateResourceFromBorrowedHandle` existen en nuestro vkd3d (`deps/vkd3d/include/vkd3d_device_vkd3d_ext.idl:101-132`).
- El recurso prestado nace en `D3D12_RESOURCE_STATE_COMMON` con layout `VK_IMAGE_LAYOUT_GENERAL` (`libs/vkd3d/resource.c`, `d3d12_resource_create_borrowed`: `common_layout = VK_IMAGE_LAYOUT_GENERAL` con layouts unificados).
- La imagen forzada no tiene metadatos (`DISABLE_DCC|NO_HTILE`), así que el layout no cambia nada en RADV. Las sondas lo confirmaron: leyeron bien sin transición posterior a los datos.

### 0.4 El driver [L]
- `env.sh:8` exporta `VK_DRIVER_FILES=$root/deps/mesa-inst/...` sin dejar que se pise, y `run.conf` se lee **antes**.
- `.scratch/mesa-inplace-inst` (fase 2 de las sondas) ya es exactamente el driver del juego más el parche de forzado, con el mismo `radv-build-id` (`2980c8b1…`).
- `setup.sh` `step_mesa` solo corre `meson setup` si no existe `build.ninja`, y no pasa `-Dradv-build-id` (`setup.sh:148-158`). `tools/patch.sh mesa` regenera `patches/mesa.patch` y el stamp, así que `setup.sh mesa` no vuelve a descargar.

---

## 1. Fase I-1: modo 10 en su lugar

**Interruptor:** `VICTORY_TEX_IN_PLACE=1` (como Lloyd), con sub-interruptores para el experimento:
- `VICTORY_TEX_IN_PLACE_MAX=<n>`: textura número n+1 en adelante → copia host;
- `VICTORY_TEX_IN_PLACE_FORMATS=bc1,bc3,bc4,bc5,bc7,raw8,raw16`;
- `VICTORY_TEX_IN_PLACE_LOG=1`.

### 1.0 Driver (paso previo; fuera del juego hasta que se apruebe el último)
1. **Para el primer experimento** no hace falta tocar `deps/`. Una línea en `env.sh:8`: `export VK_DRIVER_FILES=${VICTORY_ICD:-$root/deps/mesa-inst/share/vulkan/icd.d/radeon_icd.x86_64.json}`. Se corre con `VICTORY_ICD=/home/emilianolx/victorylinux/.scratch/mesa-inplace-inst/share/vulkan/icd.d/radeon_icd.x86_64.json`.
   - Ese driver tiene el mismo build-id, así que **las cachés de pipelines (Mesa y vkd3d) siguen sirviendo**.
2. **Para adoptarlo:**
   - aplicar `runs/github-ideas/radv-inplace-force.diff` en `deps/mesa` y correr `tools/patch.sh mesa`, que actualiza `patches/mesa.patch` y el stamp;
   - cambiar `setup.sh` `step_mesa`: en la línea de `meson setup`, agregar `${RADV_BUILD_ID:+-Dradv-build-id=$RADV_BUILD_ID}`; antes de `meson install`, `[ -n "${RADV_BUILD_ID:-}" ] && meson configure "$b" -Dradv-build-id="$RADV_BUILD_ID"` (el build dir ya existe y no se vuelve a hacer el setup);
   - correr `RADV_BUILD_ID=2980c8b1a03c3c54bfdf870b80031957b45604b6 ./setup.sh mesa`.
   - Fijar el id es correcto **solo porque el parche no toca el compilador de shaders**. Documentarlo en `setup.sh`: con un parche futuro que cambie la generación de código, no se puede fijar.

### 1.1 Qué texturas califican
`victory-formats/src/in_place.rs` (`candidate` + `pick`, portado de `f0ed7233`), con estos cambios:

| Condición | Cómo se mide | Dónde |
|---|---|---|
| 2D, 1 slice, 1 muestra | `desc[0]==3`, `desc[7]&0xffff==1`, `desc[9]<=1` | `candidate` (como Lloyd) |
| Modo 10 explícito | `desc[11] == 0x10a` (el `0x106` = `4KB_D` vale igual con `FORCE_4KB_D`; el `layout 0` es `4KB_S` → I-2) | `candidate` |
| Formato | **I-1a:** BC1–BC7 (`bc()`); **I-1b:** además 8/16 B sin comprimir: `R16G16B16A16_*` (10–14), `R32G32_*` (15–17), `R32G32B32A32_*` (1–4) | `pick`, tabla DXGI→VkFormat/typeless |
| El título no la escribe por GPU | (a) `desc[12] & 0x7 == 0` (ni RT, ni DS, ni UAV); (b) no tiene "copy origin" (`texture::has_copy_origin`); (c) no hay un recurso escribible colocado encima del rango (consulta al registro de recursos colocados de `resource.rs`, el mismo que usan `in_existing_heap`/`alias_of`); (d) **dinámico:** al ver una copia, resolve o vista UAV con destino en ese rango, se abandona (§1.4) | `tex_in_place::eligible` + ganchos |
| Páginas visibles para la GPU en el espejo | `um::covers(at, size)` (todas sus páginas de 64 KiB cubiertas), `!um::cpu_ask(...)`, cabe en un solo `CHUNK` del espejo (`heap_at`) | `um::heap_at` (portado) |
| Entorno seguro | `RADV_VUM_AUDIT != "1"`, `VICTORY_LAZY_HIDDEN` apagado y `um` sin `refused`. Si no, la función se apaga entera con un aviso | `tex_in_place::on()` |
| Alineación | `address % alignment == 0` (64 KiB en `64KB_D`) y `req.size == t.size` del driver | `make` (como Lloyd) |

### 1.2 Creación (portar `crates/victory-gpu/src/tex_in_place.rs` de `f0ed7233`, 368 líneas)
- Se usa casi tal cual:
  - `vk()`: `ID3D12DeviceExt::GetVulkanHandles` → `VkDevice`; `vkGetDeviceProcAddr` para `vkCreateImage`, `vkGetImageMemoryRequirements`, `vkBindImageMemory` y `vkDestroyImage`;
  - `make()`: `heap_at` → `GetVulkanHeapInfo` → `vkCreateImage(FORCE_* | MUTABLE_FORMAT, TILING_OPTIMAL, SAMPLED | TRANSFER_SRC)`, chequeos de tamaño, alineación y tipo de memoria, `vkBindImageMemory(memory, heap_offset + offset)` y `CreateResourceFromBorrowedHandle`;
  - el mapa `MADE` con `Texture | Refused | Later`.
- Cambios:
  - Para cargar Vulkan, en lugar de `um::vulkan_symbol` (de Lloyd: `LoadLibraryA("vulkan-1.dll")`) usar el cargador que `um.rs` ya tiene (`symbol(library, c"vkMapMemory2")`, `um.rs:~640`), y exponer una `pub(crate) fn vk_proc(name)`.
  - Agregar `um::heap_at(start, len)` (25 líneas de Lloyd, `um.rs` junto a `mirrored()`). En nuestro árbol es `mirrored(chunk)` + `covers` + `cpu_ask`.
  - **Vida útil:** Lloyd guarda el recurso "para siempre". Mientras el título reusa direcciones con descriptores nuevos, crecen los `VkImage` y los recursos vkd3d (solo metadatos; la memoria es el espejo). I-1a usa el tope `MAX`; I-1c agrega la liberación: cuando un slot deja de mostrar la textura y el título libera o reemplaza el recurso colocado (`resource.rs`, donde se desregistra), se manda a `host::retire` (se suelta cuando terminan los envíos en curso, como las copias host).
  - **Heat:** llamar `um::heat(address, size)` al crear y al ligar a un slot. Así la residencia puede subir las páginas calientes a VRAM: muestrear desde GTT cuesta GPU (§1.7).

### 1.3 Conexión con el descriptor del título (puntos de cambio en nuestro árbol)
Los ganchos son los mismos que en `f0ed7233`; las líneas son las del HEAD `4059110`:
- **`descriptor/host.rs`:**
  - `fn in_place(view) -> bool` y `fn in_place_srv(view, at) -> Option<Kept>`, junto a `placed_texture` (`:5418`). `in_place_srv` arma `srv_desc(words)` con el **mip inicial y el tope de mips del título** (así no lee niveles todavía no transmitidos), verifica `fits(...)` y que no sea BC typeless, y si falla hace `give_up`.
  - `make_descriptor`, rama `View::Placed(unordered, resource, desc)` (`:5059`): antes de `placed_texture(view)`, `if !*unordered && let Some(kept) = in_place_srv(view, at) { return Some(kept) }`.
  - `placed_texture` (`:5418`): `if in_place(view) { return None }`. Así la pasada (`draw.rs:3684`), `readable_inner` (`draw.rs:6709`), `begun_before` (`:333`) y `make_descriptor` no crean ni suben una copia host.
  - `note_buffer` (`:3106-3109`): `Some(v @ View::Placed(false, resource, _)) if resource[0] != 1 => { PLACED_TEXTURE_SLOTS…; !in_place(v) }`. El slot **no entra** en la cola de texturas (`queue_texture(index, false, …)`), así que la pasada no lo mira, no lo sondea ni lo sube.
  - El slot **no se posterga** (`:3657`): `let later = !for_draw && (view.is_buffer() || waiting.is_some()) && !in_place(&view);`. Se crea en el momento, sin espera.
  - `placed_view` (registro por memoria, `:3124`): **conservarlo**. Si después se abandona la textura (§1.4), hace falta encontrar sus slots por dirección.
- **`resource.rs`:**
  - `texture_at` (`:3896`): si `tex_in_place::known(address, desc)`, contar `IN_PLACE_COPIED` y avisar (como Lloyd). **Debe quedar en 0.**
  - `in_existing_heap` (`:3099`): `known → None`.
- **`lib.rs`:** `mod tex_in_place;`.

### 1.4 Abandono dinámico (escrituras de GPU del título)
- Ganchos `tex_in_place::gpu_written(address, len)` en:
  - `list.rs` `copy_texture_region` (`:1057`, `_x` `:1395`), `CopyResource`, `ResolveSubresource*`, cuando el destino es un recurso colocado;
  - `make_descriptor`, cuando llega una `View::Placed(true, …)` (UAV) sobre ese rango.
- Efecto:
  - `MADE[k] = Refused`;
  - contador `in_place_given_up_gpu`;
  - **re-encolar** los slots que la muestran: `HostHeap::requeue_placed(start, end)` es nuevo, usa `self.placed.slots_in(start, end)` y llama `queue_texture(slot, true, …)` con `Why::View`, sin anular el slot.
  - La pasada crea la copia host y reescribe el slot. Mientras tanto se sigue viendo la imagen en su lugar, siempre mapeada.
- `texback` (copias de vuelta a memoria del título) no afecta: escribe en memoria del título, que la imagen ve.

### 1.5 La pasada y los refrescos para estos slots
- No entran en la cola (`note_buffer`) y `placed_texture` devuelve `None`, así que `heap_textures` (`draw.rs:3996`) los salta: `continue` en `:3684`.
- `Staging::refresh`, las miradas, `compare_source` y `PreludeUpload` no existen para ellos, porque no tienen copia host.
- `remapped` / `texture_writes` (`descriptor/host.rs:757`, `:833`, `:2496`) siguen marcando como pendientes los slots del registro `placed`. Para que no generen trabajo inútil, filtrar en `:2496`/`:2581` con `retain(|s| !self.in_place_slot(s))`; alcanza con un bit por slot que fije `make_descriptor`.

### 1.6 Invariantes y blindaje contra fallos de página
1. **La imagen solo se liga a memoria del espejo** (`heap_at`): nunca a heaps de vkd3d ni a memoria propia que pueda liberarse.
2. **El espejo vive más que la imagen.** VIctory no destruye espejos (`um.rs` `state.mirrors`). Agregar un `debug_assert` en cualquier camino futuro que lo haga y, como defensa, que `heap_at` guarde un clon del `ID3D12Heap` en la entrada `MADE`.
3. **`RADV_VUM_AUDIT=1` prohíbe la función:** `on()` devuelve `false` si `std::env::var("RADV_VUM_AUDIT") == "1"`, porque es el único camino de `CLEAR` sobre un espejo vivo.
4. **Todo el rango dentro del espejo y del chunk**, controlado por `covers` + `CHUNK` en `heap_at`.
5. **Sin escrituras de GPU** (§1.1 y §1.4). Si se escapa una, el resultado es una imagen vieja, no un fallo.
6. **Vigilancia:** contador `in_place_unmapped_guard`. Si `um::holds(at, len)` deja de ser verdadero para una textura viva (el título liberó la reserva), se abandona como en §1.4. Con `keep` sigue mapeada a contenido viejo o ceros, pero es mejor no mostrarla.

### 1.7 Sincronización
- **CPU del título contra GPU:** la consola lee en su lugar. El título solo reescribe memoria de texturas cuando sus fences dicen que la GPU terminó, y VIctory marca las fences recién al aterrizar el trabajo (`fence::set` en el aterrizaje). `LATE_FENCE` solo afecta esperas entre colas en la GPU. El preámbulo de RADV invalida las cachés en cada submit (§0.2). **No hace falta nada nuevo** [I].
- **Re-mapeos contra lecturas en vuelo:** igual que hoy para los buffers en su lugar. Un REPLACE del kernel puede quedar visible para un vuelo que todavía no terminó [I], pero solo cambia **qué página** se ve, nunca deja un hueco (§0.1). El peor caso es visual: una textura de un frame con la página nueva o vieja.
- **Rendimiento:** la textura se lee desde GTT salvo que la residencia la suba (`VICTORY_PAGES`). Hay que medir `drm-engine-gfx`: S10 midió 13 GB/s de lectura de textura desde VRAM con el patrón de la sonda; desde GTT será menos [I].

### 1.8 Contadores
**Nuevos** (`tex_in_place::line()` cada 5 s, en la línea de stats):
- `made`, `refused{size,align,type,view,typeless,env}`, `later`, `live`;
- `slots_in_place` (por frame);
- `IN_PLACE_COPIED` (**debe ser 0**);
- `given_up_gpu`, `given_up_unmapped`;
- `mb_in_place`: MB por frame de `remap_mb`/`first_mb` que caen sobre texturas en su lugar. Se cuenta en `texture/work.rs` (`remap_bytes`), cruzando rangos con `MADE`.

**Existentes que deben moverse:**
- `texture_modes` / `texture_why` (`texture/work.rs:258`, `:283-291`): el `remap_mb` atendido por la pasada baja en la proporción del modo 10 (~46–48 % si se cubre todo).
- `index_pass` (`draw.rs:7080`): `inline_ms` y `aside_ms` bajan.
- `stats: lane_stood … pass_ms` (`queue/behind.rs:1349`): baja.
- `VICTORY_TEXTURE_COSTS` (`refresh_*`, `texture_ms`, `picked_mb`, `written_uploaded_again`): bajan.
- Control de costo en GPU: `drm-engine-gfx` en fdinfo, y que `amd-evicted-vram` no suba.

### 1.9 Primer experimento (I-1a), acotado
- **Configuración:** `VICTORY_ICD=<mesa-inplace-inst> VICTORY_TEX_IN_PLACE=1 VICTORY_TEX_IN_PLACE_FORMATS=bc1 VICTORY_TEX_IN_PLACE_MAX=256 VICTORY_QUEUE_STATS=1 VICTORY_TEXTURE_COSTS=1`, en la escena del arresto. Diagnostics + `VICTORY_CAPTURE` en dos puntos fijos.
  - "Solo personajes" no se puede filtrar: VIctory no sabe a qué pertenece una textura. El tope por cantidad y formato es el acote equivalente.
- **Antes y después:** `journalctl -k --since … | grep -iE 'amdgpu.*(page fault|PROTECTION_FAULT|timeout|reset)'`.
- **Aceptación:**
  1. sin fallos de página, sin `device lost` y sin resets;
  2. `IN_PLACE_COPIED = 0` y `given_up_gpu` bajo (anotar cuáles);
  3. `made` cerca del tope y `slots_in_place > 0`;
  4. capturas sin diferencias visibles en personajes ni ropa (comparación A/B en los mismos frames);
  5. `mb_in_place > 0` y `index_pass inline_ms` o `pass_ms` igual o menor.
- **Después:**
  - **I-1b:** todos los BC sin tope → objetivo `pass_ms`/`refresh_*` −40 % en ráfagas y `remap_mb` atendido por la pasada −45 %, sin pérdida de fps en tramos fluidos (por el costo GTT);
  - **I-1c:** liberación;
  - **I-1d:** 8/16 B sin comprimir.

### 1.10 Esfuerzo
- Port de `tex_in_place.rs` + `victory-formats/in_place.rs` + ganchos de descriptor y recursos + `heap_at`: **2–3 días**.
- Abandono dinámico + re-encolado: 1–2 días.
- Contadores: 0,5 día.
- Driver: 0,5 día.
- **Total I-1a/b: alrededor de 1 semana**; I-1c, 2 días más.
- **Se reusa de `f0ed7233`:** `tex_in_place.rs` (casi entero), `in_place.rs` (`candidate`/`pick`/`bc`/`key`, más la tabla de 8/16 B), los 6 ganchos de `descriptor/host.rs`, los 2 de `resource.rs` y el `heap_at` de `um.rs`.
- **No se reusa:** `Gfx12Mode` (es un flag de forzado según `gfx_level`; los valores de flag son los mismos), los diagnósticos de "zero census", `pixel_trace` ni `paint sites`.

---

## 2. Fase I-2: modo 5 por permutación en GPU

**Interruptor:** `VICTORY_TEX_PERMUTE=1` (independiente de I-1), con `_MAX` y `_FORMATS` como en I-1.

### 2.1 Qué califica
- Lo mismo que en I-1, salvo el modo: `desc[11] == 0x105` **o** `desc[11] == 0` en 2D sin RT, DS ni UAV. `resource.rs:178` interpreta `0` como `SW_4KB_S`.
- Formatos BC (8/16 B); I-2b agrega los sin comprimir de 8/16 B.

### 2.2 Estructura (módulo nuevo `crates/victory-gpu/src/texture/permute.rs`)
- **Por textura:** un `ID3D12Heap` propio (`DEFAULT`, en VRAM, con `ALLOW_ALL_BUFFERS_AND_TEXTURES`) del tamaño de la textura según la consola. Dentro:
  - una imagen `FORCE_4KB_D` creada como en I-1 (`GetVulkanHeapInfo` + `vkCreateImage` + `vkBindImageMemory` + `CreateResourceFromBorrowedHandle`);
  - un buffer colocado de D3D12 en el **mismo offset**, como alias con UAV: el destino de la permutación.
  - Para el descriptor del título se usa la imagen; para escribir, el buffer. Es el mismo esquema alias que S5P.
- **El dispatch:** HLSL compilado con el `dxc` que VIctory ya usa para sus compute propios (`host/send.rs` `SCATTER`, `host/rtbench.rs`).
  - Entradas: SRV raíz con `um::gpu_at(address, len)` (lee la memoria del título por dirección; ya hace `lazy::want` + `heat`) y UAV raíz con el VA del buffer alias.
  - Constantes raíz: `{elements, eb_log2, pages}` y la tabla de páginas sucias.
  - **La permutación es aritmética** (salida de la sonda: `S5P permutation 8B`/`16B`):
    - 8 B (ranuras de 5 bits `s4..s0`): `P8(s) = (s&3) | ((s>>3)&1)<<2 | ((s>>4)&1)<<3 | ((s>>2)&1)<<4`;
    - 16 B (ranuras de 4 bits): `P16(s) = ((s>>2)&1) | (s&1)<<1 | ((s>>3)&1)<<2 | ((s>>1)&1)<<3`.
    - Verificarlas contra las tablas de la sonda con un test de CPU en `victory-formats`.
  - **Es local por bloque de 4 KiB** (S y D comparten cada microbloque de 256 B: test `s_to_d_permutation`). Alcanza con permutar **solo las páginas escritas o re-mapeadas**, no la textura entera. Un hilo por elemento de cada página de 64 KiB sucia.

### 2.3 Disparo, sin hash de CPU
- Los mismos avisos que hoy hacen pendiente un slot: `descriptor/host.rs` `texture_writes` (`:757`) y `remapped_by` (`:842`), con origen DirectStorage, mapeo o kernel.
  - Se agrega `permute::dirty(start, end)`: un mapa de intervalos por dirección hacia la textura permutada, que acumula páginas sucias y una versión.
  - Los slots permutados se excluyen de la cola de texturas como en I-1 (`note_buffer`).
- **Primer uso del frame:** donde hoy `readable_inner` (`draw.rs:6707`) o la pasada piden subir una textura, para una permutada con versión pendiente se agrega `list.defer_step(Step::Permute(...))`. Es una variante nueva de `enum Step` (`host.rs:2375`), junto a `Step::Texture(PreludeUpload)`, que se graba en el **prelude** de esa lista (`host.rs:5889`):
  1. barrera de aliasing (imagen → buffer) + transición a UAV;
  2. dispatch sobre las páginas sucias;
  3. barrera UAV + aliasing (buffer → imagen) + transición a `PIXEL|NON_PIXEL_SHADER_RESOURCE`.
- El orden contra frames anteriores que todavía muestrean la imagen lo dan esas barreras de D3D12 en la misma cola, igual que hoy una subida `CopyTextureRegion` en el prelude.
- **Sin miradas ni hash.** Para escrituras que nadie avisa (hoy `looks_told = 0`; las miradas encuentran cambios en 0,24 de cada 41), una **re-permutación completa de baja frecuencia** (`VICTORY_TEX_PERMUTE_RELOOK_S`, por defecto 2 s por textura visible). Cuesta GPU, no CPU: 2,5 ms por 34 MB desde GTT [M].
- **Regla de mapeo:** lee la memoria del título por el espejo (`gpu_at`), siempre mapeado (§0.1). Escribe en un heap propio que vive tanto como la entrada; se libera con `host::retire`.

### 2.4 Invariantes y riesgos
- **El dispatch nunca escribe fuera del heap:** `limit` en constantes raíz y `if (idx >= limit) return` (la lección de S10BC); `assert` en CPU de `pages * 65536 <= size`.
- La entrada no lee fuera de la textura: las páginas sucias se recortan contra `[address, address + size)` antes de grabar.
- **El tamaño de push o constantes raíz sale de un solo `#[repr(C)]` por shader** (dos errores de este tipo en las sondas).
- **Costo de VRAM:** un heap por textura permutada, del mismo tamaño que la copia host actual, que reemplaza. Sin heaps de staging en RAM: **ahorra GTT**.
- `LAZY_HIDDEN` encendido haría que `gpu_at` revele páginas (`lazy::want`), lo cual es correcto, pero reaparece el costo VA. Por eso I-2 se prueba con `LAZY_HIDDEN` apagado, como I-1.

### 2.5 Contadores
- **Nuevos:**
  - `permute: textures, dispatches, pages, mb, relooks, gpu_ms` (timestamps alrededor de los dispatches del prelude, como `rtstamps`);
  - `slots_permuted`;
  - `PERMUTED_COPIED` (copias host pedidas para permutadas; **debe ser 0**).
- **Existentes que deben bajar:** `remap_mb` atendido por la pasada (−47–50 % del modo 5), `index_pass`, `pass_ms`, `refresh_*`, `picked_mb`, `looks_same`.
- **No debe subir más de unos 3 ms en ráfagas:** `drm-engine-gfx`.

### 2.6 Primer experimento (I-2a)
- **Configuración:** `VICTORY_TEX_PERMUTE=1 VICTORY_TEX_PERMUTE_FORMATS=bc1 VICTORY_TEX_PERMUTE_MAX=256`, misma escena y mismas capturas. Antes, un test de unidad en `cargo test` (CPU, sin GPU) que compare la permutación aritmética con `Layout::offset` de 4KB_S y 4KB_D.
- **Aceptación:**
  1. sin fallos ni resets;
  2. `PERMUTED_COPIED = 0`;
  3. capturas iguales;
  4. `permute gpu_ms ≈ mb / 13 GB/s`;
  5. `pass_ms`/`refresh_*` bajan.
- **Después:** **I-2b**, sin tope y todos los BC. Con **I-1 + I-2** juntos, objetivo: los +12,5 ms de la pasada y los ~10 ms de refrescos en ráfagas pasan casi enteros a unos 2–3 ms de GPU.

### 2.7 Esfuerzo
- Módulo `permute.rs` (heap, imagen prestada, buffer alias, registro de intervalos, `dirty`): 3–4 días.
- `Step::Permute` y prelude con barreras: 2 días.
- Shader HLSL y test de la permutación: 1 día.
- Re-permutación de baja frecuencia: 1 día.
- Contadores: 0,5 día.
- **Total: alrededor de 1,5–2 semanas.**
- Se reusa de I-1 la creación de la imagen prestada (`vk()`, el flag y `CreateResourceFromBorrowedHandle`) y los ganchos de exclusión de cola. De las sondas: la permutación y su validación.

---

## 3. Orden recomendado y puertas
1. **I-1.0:** `VICTORY_ICD` en `env.sh`; el juego arranca con `mesa-inplace-inst` y la función apagada. **Puerta:** mismos fps y las cachés sin re-preparar.
2. **I-1a** (BC1, tope 256). **Puerta:** §1.9.
3. **I-1b** (todos los BC, sin tope). **Puerta:** fps en tramos fluidos ±2 % y menos tiempo de pasada en ráfagas.
4. **I-2a** → **I-2b**.
5. **I-1c** (liberación) e **I-1d / I-2b** (8/16 B sin comprimir).
6. Adoptar el parche en `patches/mesa.patch` con `RADV_BUILD_ID` fijado (§1.0.2).

**Riesgo transversal: fallos de página → reset.**
- En lo que se liga, el blindaje es estructural: solo memoria del espejo, que nunca está sin mapear salvo con `audit` o si el espejo se destruye, y ambos quedan prohibidos.
- En los compute propios (I-2): `limit` en cada shader, asserts en CPU, structs de push únicos y casos chicos primero.
- **En cada corrida de prueba:** `journalctl -k` antes y después. Ante el primer fallo de página, apagar la función y no avanzar de fase.
