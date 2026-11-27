# In-place memory en Linux + RADV: investigación y límite

Fecha: 2026-11-26 · Máquina: RX 7700 XT (RDNA3, 12 GB, ReBAR 16 GB), Wine 11.22 + vkd3d-proton (compilado de source) + DXVK.

## Objetivo

El fork `XaviFortes/VIctory-RDNA` (fork de avatarmanz, tuneado para RDNA3) reporta **23 fps** en Series X 4K gracias al **in-place memory** (zero-copy): la GPU lee la RAM del título directamente por ReBAR, sin copiar. Nuestro techo sin in-place es ~5 fps. Perseguimos traer ese in-place a Linux.

## Mecanismo

VIctory abre la memoria del título como heap D3D12 y coloca un buffer encima:

```
VIctory: OpenExistingHeapFromAddress1(view, size)
  → vkd3d-proton: vkd3d_import_host_memory()
    → Vulkan: VK_EXT_external_memory_host (import del puntero host)
      → RADV: importa en un memory-type (ReBAR o RAM de sistema)
  → shaders leen la GPU VA cruda (GetGPUVirtualAddress)
```

El import debe caer en el tipo **ReBAR** (`DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT`, type 3, heap VRAM) para que la GPU lea la RAM del título en su lugar.

## Qué se midió (paso a paso)

1. **El import fallaba** con `E_OUTOFMEMORY` (`0x8007000e`): vkd3d-proton mapeaba el heap `WRITE_BACK` → READBACK → `HOST_VISIBLE|HOST_CACHED` (no device-visible), y RADV lo rechazaba. Caía a un buffer de copia vacío → pantalla negra.
2. **Fix en vkd3d-proton**: `WRITE_BACK`→`WRITE_COMBINE` y `MemoryPoolPreference L0`→`L1` para que el heap custom seleccione el tipo ReBAR. El import dejó de fallar, pero seguía cayendo en **type 2** (`HOST_VISIBLE|HOST_COHERENT`, RAM de sistema).
3. **Forzar `DEVICE_LOCAL`** en `vkd3d_import_host_memory` no lo cambió: el import **intenta** type 3 (ReBAR), pero el resultado final es type 2 (RAM de sistema). O sea, `vkAllocateMemory` para type 3 **falla** silenciosamente y cae al fallback.

## El repro mínimo (`.scratch/`)

`test.c` (lectura por descriptor) y `test2.c` (lectura por **GPU VA cruda** con `buffer_reference` + push constant), más `test.comp`/`test2.comp`. Ambos **pasan**:

```
importing into memType[3] (DEVICE_LOCAL|HOST_VISIBLE|HOST_COHERENT)
GPU read back: 0x12345678 / 0xdeadbeef  →  OK
```

Demuestran que **RADV + ReBAR + VK_EXT_external_memory_host + buffer device address funcionan perfecto** para memoria **anónima** (`malloc`).

## La causa raíz (corregida)

RADV **rechaza `VK_EXT_external_memory_host` en TODOS los memory types** (no solo ReBAR) para memoria **write-watched** y **file-backed**:

| | anon (malloc) | file-backed (MapViewOfFile) | VirtualAlloc + MEM_WRITE_WATCH |
|---|---|---|---|
| ReBAR (type 3, 4, 9) | ✅ OK | ❌ `VK_ERROR_INVALID_EXTERNAL_HANDLE` | ❌ rechazado |
| RAM de sistema (type 2, 5) | ✅ OK | ❌ rechazado | ❌ rechazado |

El título abría el heap con **`MapViewOfFile`** (file-backed) y la reserva 32-bit llevaba **`MEM_WRITE_WATCH`** (`xmem.rs`). Por eso el import fallaba.

Además había un **bug en vkd3d-proton** (`vkd3d_import_host_memory`): el fallback pasaba `pNext` en vez de `&import_info`, creando un **buffer vacío sin respaldar** (no importaba el puntero del host). `OpenExistingHeapFromAddress1` devolvía `S_OK`, la GPU leía `0x00000000` → **pantalla negra**.

## El fix (sin parchear RADV)

1. **`xmem.rs`**: la reserva 32-bit (el heap de gráficos) **sin `MEM_WRITE_WATCH`**.
2. **`port.rs`**: si el rango no es una sección, abrir el heap **directo sobre la dirección** (`OpenExistingHeapFromAddress`), no con `MapViewOfFile`.
3. **vkd3d-proton**: el fallback devuelve **error** en vez de un buffer vacío (el caller cae al path de copia, no a pantalla negra).

Resultado medido:

```
imported host memory ... into type 3 flags 0x7   ← ReBAR, OK
```

El in-place **zero-copy en ReBAR funciona en Linux + RADV**, con imagen correcta.

## Conclusión (corregida)

**El in-place sí es posible en Linux + RADV** (reserva anónima sin write-watch + heap abierto directo). **Pero no da más fps en esta máquina**: el cuello no es el espejado de memoria (que el in-place elimina), sino la **lógica del título + la traducción de la capa en el CPU** (5600X de 6 núcleos). Además, poner buffers grandes in-place por PCIe puede ser *más lento* que dejarlos en GDDR6 (el "naive in-place" que el propio fork rdna documentó como regresión).

Así que: **feature correcto, pero sin ganancia de fps aquí**. El salto a 20+ fps sigue siendo de hardware (más núcleos) o Windows nativo, no de este fix.

## Lo que quedó

- **~5 fps estable** (`rdna-safe`, sin in-place) — el techo real en Linux.
- **3 fixes en vkd3d-proton** (commit `dac365b`, rama `inplace-rebar` en `.scratch/vkd3d-proton`; patch en `vkd3d-inplace-rebar.patch`): hacen que `OpenExistingHeapFromAddress` intente ReBAR correctamente. Aporte real a la comunidad Linux.
- **Repro mínimo** (`.scratch/test.c`, `test2.c`, `test.spv`, `test2.spv`) — demuestra el mecanismo y el límite.
- 2 PRs a ava: `fence` (WaitOnAddress) y `docs/LINUX.md`.

## Estado de ramas/builds

- Rama `ava-new` = `rdna/main` (`2c5a3952`) + null-blob (`52eab445`) + WaitOnAddress (`3eb1c949`). Build en `target-avanew`.
- vkd3d-proton con el fix ReBAR: `.scratch/vkd3d-proton` (rama `inplace-rebar`), DLLs ya instaladas en `.wine-victory`.
- Runner estable: `run-rdna-safe.sh` (~5 fps, sin in-place).

## Próximo paso si se retoma

1. **Parche a RADV** para importar memoria file-backed en ReBAR (el único camino real al in-place en Linux).
2. O **copiar la sección a memoria anónima** una vez y re-importar — pero mata el zero-copy que era todo el punto.


---

## ✅ ACTUALIZACIÓN: el in-place SÍ funciona en Linux (shim ANONONLY)

Después de escrito lo de arriba, el PR [#274](https://github.com/avatarmanz/VIctory-7900XTX/pull/274) de Serph91P dio la causa exacta:

> "Under Wine with vkd3d-proton on RADV, `OpenExistingHeapFromAddress1` on a view of a section is accepted, but the import of the view's pages is refused by the kernel (**libdrm asks for anonymous memory only; a section's view has a file behind it**) and vkd3d-proton opens the heap on fresh memory of its own without saying so. Buffers placed in it read zeros."

**El kernel/libdrm pone `AMDGPU_GEM_USERPTR_ANONONLY` en el ioctl `DRM_IOCTL_AMDGPU_GEM_USERPTR`** y rechaza memoria con archivo detrás. El fix: un **shim LD_PRELOAD** que intercepta el `ioctl` (request `0xc0186451`) y limpia el flag `ANONONLY` (bit 1, offset 16 del `drm_amdgpu_gem_userptr`).

Con el shim:
```
in place: a heap opened on a view of a section shows the card the view's bytes  seen=true
renderer port 1: title memory in place, read and written by the card...
```

- **Gráficos correctos** (no negro).
- **fps: 5.20 → 6.4–7.5** (pico 7.5) con `VICTORY_PORT_CONSTANTS=1` + el shim.
- Runnable: `run-inplace.sh` (coolfox + `PORT_CONSTANTS=1` + `LD_PRELOAD=anononly_shim.so`).

El shim está en `anononly_shim.c` (compilar con `gcc -shared -fPIC -o anononly_shim.so anononly_shim.c -ldl`).

**Advertencia**: limpiar `ANONONLY` deja importar memoria file-backed como user pointer de la GPU. Funciona (+ gráficos bien) pero es salirse de lo que el kernel permite; un fallo serio (kernel/driver) podría inestabilizar. Usar sabiendo esto.
