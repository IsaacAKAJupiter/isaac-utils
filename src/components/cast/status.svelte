<script lang="ts">
    import { sendCast, type CastState } from '../../stores/cast';

    let { cast }: { cast: CastState } = $props();

    let pin = $state('');
    let pinInput = $state<HTMLInputElement>();
    let pairingWith = $derived(cast.pin?.receiver);

    // Start over for every receiver.
    $effect(() => {
        if (!pairingWith) return;
        pin = '';
        pinInput?.focus();
    });

    let title = $derived.by(() => {
        switch (cast.phase) {
            case 'connecting':
                return `Connecting to ${cast.on}…`;
            case 'waiting':
                return `Waiting for ${cast.on}…`;
            case 'casting':
                if (cast.desktop?.picking) {
                    return `Pick a screen to cast to ${cast.on}`;
                }
                if (cast.paused) return `Paused on ${cast.on}`;
                return `Casting ${cast.castingPicture ? 'screen' : 'sound'} to ${cast.on}`;
            default:
                return 'Not casting';
        }
    });
    let details = $derived.by(() => {
        if (cast.phase === 'off') return cast.message;
        if (cast.phase === 'waiting') {
            return 'Open the app there. On a phone, also tap Receive on this device.';
        }
        if (cast.desktop?.picking) {
            return 'Your desktop opened a window for it.';
        }
        if (cast.phase === 'casting' && cast.castingPicture) {
            const reason = cast.reduced
                ? ", because the receiver couldn't keep up"
                : '';
            return `Everything on that screen is visible there, including notifications. Sending ${cast.sending}${reason}.`;
        }
        return '';
    });

    function submitPin(event: SubmitEvent) {
        event.preventDefault();
        if (/^\d{6}$/.test(pin.trim())) {
            sendCast({ do: 'pin', pin: pin.trim() });
            pin = '';
        }
    }
</script>

<div class="bg-accent rounded-sm p-4 mb-4">
    {#if cast.pin}
        <form
            class="flex flex-wrap gap-2 items-center justify-between"
            onsubmit={submitPin}
        >
            <label for="cast-pin">
                Type the PIN shown on {cast.pin.receiver}
            </label>
            <div class="flex gap-2 items-center">
                <input
                    id="cast-pin"
                    class="input w-24! text-center"
                    type="text"
                    inputmode="numeric"
                    autocomplete="off"
                    maxlength="6"
                    bind:value={pin}
                    bind:this={pinInput}
                />
                <button class="main-btn w-24!" type="submit">Pair</button>
                <button
                    class="red-btn w-24!"
                    type="button"
                    onclick={() => sendCast({ do: 'stop' })}
                >
                    Cancel
                </button>
            </div>
        </form>
        <p class="text-xs mt-1" aria-live="polite">
            {cast.pin.wrong
                ? 'That PIN was wrong. It shows a new one now.'
                : 'You only need to do this once.'}
        </p>
    {:else}
        <div class="flex flex-wrap gap-2 items-center justify-between">
            <p aria-live="polite">{title}</p>
            {#if cast.phase !== 'off'}
                <div class="flex gap-2">
                    {#if cast.phase === 'casting'}
                        <button
                            class="main-btn w-24!"
                            onclick={() =>
                                sendCast({
                                    do: 'choose',
                                    paused: !cast.paused,
                                })}
                        >
                            {cast.paused ? 'Resume' : 'Pause'}
                        </button>
                    {/if}
                    <button
                        class="red-btn w-24!"
                        onclick={() => sendCast({ do: 'stop' })}
                    >
                        Stop
                    </button>
                </div>
            {/if}
        </div>
        {#if details}
            <p class="text-xs mt-1">{details}</p>
        {/if}
    {/if}
</div>
