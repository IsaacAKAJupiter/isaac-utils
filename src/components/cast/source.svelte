<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { castThumbnails, sendCast, type CastState } from '../../stores/cast';
    import { isMinimized } from '../../stores/main-window';
    import { monitorPositions } from '../../util/monitors';
    import Choices from './choices.svelte';

    let { cast }: { cast: CastState } = $props();

    // In the order they stand in.
    let monitors = $derived(
        [...cast.monitors].sort((a, b) => a.left - b.left || a.top - b.top)
    );
    let positions = $derived(monitorPositions(cast.monitors));
    // Without a choice, the main one is cast.
    let selected = $derived(
        cast.monitors.find((m) => m.name === cast.monitor) ??
            cast.monitors.find((m) => m.main)
    );
    // What's being cast decides during a cast, and what was picked last otherwise.
    let picture = $derived(
        cast.phase === 'off' ? cast.picture : cast.castingPicture
    );

    let interval: ReturnType<typeof setInterval>;

    function refreshThumbnails() {
        if (!picture || $isMinimized || document.hidden) return;
        sendCast({ do: 'thumbnails' }).catch(() => {});
    }

    onMount(() => {
        refreshThumbnails();
        interval = setInterval(refreshThumbnails, 1000);
    });
    onDestroy(() => clearInterval(interval));
</script>

<div class="bg-accent rounded p-4 mb-4">
    <div class="flex flex-wrap gap-2 items-center justify-between">
        {#if cast.phase === 'off'}
            <Choices
                label="What to cast"
                options={[
                    { value: true, text: 'Screen and sound' },
                    { value: false, text: 'Only sound' },
                ]}
                value={cast.picture}
                onPick={(picture) => sendCast({ do: 'picture', picture })}
            />
        {:else}
            <p>{picture ? 'Screen' : 'Only sound'}</p>
        {/if}
        {#if picture}
            <button
                class="border border-white border-opacity-50 hover:border-opacity-100 rounded px-3 py-1"
                onclick={() => sendCast({ do: 'identify' })}
            >
                Identify
            </button>
        {/if}
    </div>

    {#if picture}
        <div
            class="grid gap-3 my-4 grid-cols-[repeat(auto-fit,minmax(12rem,1fr))]"
            role="group"
            aria-label="Monitor"
        >
            {#each monitors as monitor (monitor.name)}
                <button
                    class="text-left rounded p-2 border-2 max-w-sm {monitor ===
                    selected
                        ? 'border-primary bg-bg'
                        : 'border-transparent hover:border-white'}"
                    aria-pressed={monitor === selected}
                    onclick={() =>
                        sendCast({ do: 'choose', monitor: monitor.name })}
                >
                    <div
                        class="aspect-video bg-black rounded overflow-hidden mb-1"
                    >
                        {#if $castThumbnails[monitor.name]}
                            <img
                                class="w-full h-full object-contain"
                                src={$castThumbnails[monitor.name]}
                                alt="What is on monitor {monitor.number}"
                            />
                        {/if}
                    </div>
                    <p>
                        {monitor.number}{positions.get(monitor.name)
                            ? ` · ${positions.get(monitor.name)}`
                            : ''}
                    </p>
                    <p class="text-xs">
                        {monitor.width} × {monitor.height}{monitor.main
                            ? ' · main'
                            : ''}
                    </p>
                </button>
            {/each}
        </div>

        <div class="flex flex-wrap gap-x-8 gap-y-4">
            <div>
                <p class="text-sm mb-1">Resolution</p>
                <Choices
                    label="Resolution"
                    options={[
                        { value: 1920, text: '1080p' },
                        { value: 1280, text: '720p' },
                        { value: 854, text: '480p' },
                    ]}
                    value={cast.quality.longSide}
                    onPick={(longSide) => sendCast({ do: 'choose', longSide })}
                />
            </div>
            <div>
                <p class="text-sm mb-1">Frames per second</p>
                <Choices
                    label="Frames per second"
                    options={[
                        { value: 60, text: '60' },
                        { value: 30, text: '30' },
                    ]}
                    value={cast.quality.fps}
                    onPick={(fps) => sendCast({ do: 'choose', fps })}
                />
            </div>
            <label class="block">
                <span class="block text-sm mb-2">Send sound</span>
                <input
                    class="checkbox"
                    type="checkbox"
                    checked={cast.sound}
                    onchange={(e) =>
                        sendCast({
                            do: 'choose',
                            sound: e.currentTarget.checked,
                        })}
                />
            </label>
        </div>
    {/if}
</div>
