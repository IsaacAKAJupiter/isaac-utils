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

    // Linux desktops let the user pick in their own dialog.
    let canPickAnother = $derived(
        !!cast.desktop &&
            !cast.desktop.picking &&
            (cast.phase === 'off' ? cast.desktop.remembers : !!cast.sending)
    );
    let desktopText = $derived.by(() => {
        if (cast.desktop?.picking) {
            return 'Pick a screen in the window that your desktop opened.';
        }
        if (cast.phase === 'off' && !cast.desktop?.remembers) {
            return 'Your desktop asks which screen to cast when you start.';
        }
        return 'Casts the screen you picked.';
    });

    let interval: ReturnType<typeof setInterval>;

    function refreshThumbnails() {
        if (!picture || cast.desktop || $isMinimized || document.hidden) return;
        sendCast({ do: 'thumbnails' }).catch(() => {});
    }

    onMount(() => {
        refreshThumbnails();
        interval = setInterval(refreshThumbnails, 1000);
    });
    onDestroy(() => clearInterval(interval));
</script>

<div class="bg-accent rounded-sm p-4 mb-4">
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
        {#if picture && !cast.desktop}
            <button
                class="border border-white/50 hover:border-white rounded-sm px-3 py-1"
                onclick={() => sendCast({ do: 'identify' })}
            >
                Identify
            </button>
        {/if}
    </div>

    {#if picture}
        {#if cast.desktop}
            <div class="flex flex-wrap gap-2 items-center justify-between my-4">
                <p>{desktopText}</p>
                {#if canPickAnother}
                    <button
                        class="border border-white/50 hover:border-white rounded-sm px-3 py-1"
                        onclick={() => sendCast({ do: 'pickScreen' })}
                    >
                        Pick Another Screen
                    </button>
                {/if}
            </div>
        {:else}
            <div
                class="grid gap-3 my-4 grid-cols-[repeat(auto-fit,minmax(12rem,1fr))]"
                role="group"
                aria-label="Monitor"
            >
                {#each monitors as monitor (monitor.name)}
                    <button
                        class="text-left rounded-sm p-2 border-2 max-w-sm {monitor ===
                        selected
                            ? 'border-primary bg-bg'
                            : 'border-transparent hover:border-white'}"
                        aria-pressed={monitor === selected}
                        onclick={() =>
                            sendCast({ do: 'choose', monitor: monitor.name })}
                    >
                        <div
                            class="aspect-video bg-black rounded-sm overflow-hidden mb-1"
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
        {/if}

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
