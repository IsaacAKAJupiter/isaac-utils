<script lang="ts">
    import { invoke } from '@tauri-apps/api/core';
    import { getCurrentWindow } from '@tauri-apps/api/window';
    import { onDestroy, onMount } from 'svelte';

    /** From 0 to 1 across the picture, so that it doesn't matter how big it's shown. */
    interface Point {
        x: number;
        y: number;
    }

    let picture = $state('');
    let problem = $state('');
    let busy = $state(false);
    let dragging = false;
    let corners = $state<{ from: Point; to: Point } | null>(null);
    let box = $derived(
        corners && {
            left: Math.min(corners.from.x, corners.to.x),
            top: Math.min(corners.from.y, corners.to.y),
            width: Math.abs(corners.from.x - corners.to.x),
            height: Math.abs(corners.from.y - corners.to.y),
        }
    );

    function pointAt(event: PointerEvent): Point {
        const area = (
            event.currentTarget as HTMLElement
        ).getBoundingClientRect();
        const within = (n: number) => Math.min(Math.max(n, 0), 1);
        return {
            x: within((event.clientX - area.left) / area.width),
            y: within((event.clientY - area.top) / area.height),
        };
    }

    function startDrag(event: PointerEvent) {
        if (event.button !== 0) return;
        // Keeps the drag going outside of the picture.
        (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
        const point = pointAt(event);
        corners = { from: point, to: point };
        dragging = true;
    }

    function drag(event: PointerEvent) {
        if (dragging && corners) corners.to = pointAt(event);
    }

    function endDrag() {
        dragging = false;
        // Just a click takes the whole picture again.
        if (box && (box.width < 0.005 || box.height < 0.005)) corners = null;
    }

    async function finish() {
        if (busy || !picture) return;
        busy = true;
        problem = '';
        try {
            // Also closes this window.
            await invoke('c_lens_finish', { area: box });
        } catch (e) {
            problem = `${e}`;
            busy = false;
        }
    }

    function cancel() {
        getCurrentWindow().close();
    }

    function onKey(event: KeyboardEvent) {
        if (event.key === 'Escape') cancel();
        // A button in focus gets the key itself.
        else if (
            event.key === 'Enter' &&
            !(event.target instanceof HTMLButtonElement)
        ) {
            finish();
        }
    }

    onMount(async () => {
        const window = getCurrentWindow();
        try {
            const data = await invoke<ArrayBuffer>('c_lens_picture');
            picture = URL.createObjectURL(
                new Blob([data], { type: 'image/jpeg' })
            );
        } catch (e) {
            problem = `${e}`;
        }
        await window.show();
        await window.setFocus();
    });

    onDestroy(() => URL.revokeObjectURL(picture));
</script>

<svelte:window onkeydown={onKey} />

<main class="h-screen flex flex-col p-4 gap-3 select-none">
    <div class="flex-1 min-h-0 flex items-center justify-center">
        {#if picture}
            <div
                class="relative max-h-full overflow-hidden cursor-crosshair touch-none"
                role="presentation"
                onpointerdown={startDrag}
                onpointermove={drag}
                onpointerup={endDrag}
                onpointercancel={endDrag}
            >
                <img
                    class="block max-w-full"
                    style:max-height="calc(100vh - 9rem)"
                    src={picture}
                    alt="The screen"
                    draggable="false"
                />
                {#if box}
                    <div
                        class="absolute border border-white pointer-events-none"
                        style:left="{box.left * 100}%"
                        style:top="{box.top * 100}%"
                        style:width="{box.width * 100}%"
                        style:height="{box.height * 100}%"
                        style:box-shadow="0 0 0 100vmax rgba(0, 0, 0, 0.6)"
                    ></div>
                {/if}
            </div>
        {/if}
    </div>

    {#if problem}
        <p class="text-sm text-red-400" role="alert">{problem}</p>
    {:else}
        <p class="text-sm">
            Drag over the part you want, or leave it to use the whole picture.
            Then paste it into Google Lens.
        </p>
    {/if}

    <div class="flex items-center justify-between gap-4">
        <p class="text-xs">
            Isaac Utils doesn't send the picture. Google gets it when you paste
            it.
        </p>
        <div class="flex gap-2 shrink-0">
            <button class="red-btn" onclick={cancel}>Cancel</button>
            <button
                class="main-btn w-72"
                disabled={busy || !picture}
                onclick={finish}
            >
                Copy and Open Google Lens
            </button>
        </div>
    </div>
</main>
