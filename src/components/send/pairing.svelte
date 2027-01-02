<script lang="ts">
    import { sendLink, type LinkPairing } from '../../stores/link';

    let { pairing }: { pairing: LinkPairing } = $props();

    let pin = $state('');
    let incomplete = $state(false);
    let pinInput = $state<HTMLInputElement>();

    $effect(() => {
        if (pairing.step === 'typing') pinInput?.focus();
    });

    function submitPin(event: SubmitEvent) {
        event.preventDefault();
        const typed = pin.replaceAll(' ', '');
        incomplete = !/^\d{6}$/.test(typed);
        if (incomplete) return;
        sendLink({ do: 'pin', pin: typed });
        pin = '';
    }
</script>

<div class="bg-accent rounded-sm p-4">
    {#if pairing.step === 'connecting'}
        <p class="mb-4" aria-live="polite">Connecting to {pairing.name}…</p>
    {:else if pairing.step === 'showing'}
        <p>{pairing.name} wants to pair. Type this there:</p>
        <p class="text-4xl my-4 tracking-widest select-all">{pairing.pin}</p>
        <p class="text-xs mb-4">
            If you didn't ask for this, press Cancel. A paired device can send
            you things.
        </p>
    {:else}
        <form onsubmit={submitPin}>
            <label for="send-pin">
                Type the 6 digits that {pairing.name} shows
            </label>
            <div class="flex gap-2 items-center mt-2">
                <input
                    id="send-pin"
                    class="input w-28! text-center"
                    type="text"
                    inputmode="numeric"
                    autocomplete="off"
                    maxlength="7"
                    aria-describedby="send-pin-note"
                    bind:value={pin}
                    bind:this={pinInput}
                    oninput={() => (incomplete = false)}
                />
                <button class="main-btn w-24!" type="submit">Pair</button>
            </div>
        </form>
        <p id="send-pin-note" class="text-xs mt-1 mb-4" aria-live="polite">
            {#if incomplete}
                It has 6 digits.
            {:else if pairing.wrong}
                That was wrong. It shows a new one now.
            {:else}
                You only need to do this once.
            {/if}
        </p>
    {/if}
    <button class="red-btn w-24!" onclick={() => sendLink({ do: 'cancelPairing' })}>
        Cancel
    </button>
</div>
