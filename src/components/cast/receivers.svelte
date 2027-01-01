<script lang="ts">
    import { sendCast, type CastState } from '../../stores/cast';
    import LearnMore from './learn-more.svelte';

    let { cast }: { cast: CastState } = $props();

    let typingAddress = $state(false);
    let address = $state('');
    let addressWrong = $state(false);

    // Sound doesn't need the encoder.
    let cannot = $derived(cast.picture && cast.encoder === 'missing');
    let noneHere = $derived(!cast.receivers.some((r) => r.here));

    function start(receiver: { id: string; name: string; address: string }) {
        sendCast({
            do: 'start',
            id: receiver.id,
            name: receiver.name,
            address: receiver.address,
            picture: cast.picture,
        });
    }

    function submitAddress(event: SubmitEvent) {
        event.preventDefault();
        const typed = address.trim();
        const [, ip, port] =
            /^(\d{1,3}(?:\.\d{1,3}){3})(?::(\d{1,5}))?$/.exec(typed) ?? [];
        addressWrong =
            !ip ||
            ip.split('.').some((part) => +part > 255) ||
            +(port ?? 1) > 65535;
        if (!addressWrong) start({ id: '', name: typed, address: typed });
    }
</script>

<div class="bg-accent rounded-sm p-4">
    <p>Cast to</p>
    {#if cannot}
        <p class="mt-2">
            This computer can't cast its screen yet, because no video encoder
            works. <LearnMore />
        </p>
        <p class="text-xs mt-1">Only sound still works.</p>
    {:else}
        {#if noneHere}
            <p class="text-xs mt-1">
                Looking for phones and TVs. Open the app there, on the same network.
                On a phone, also tap Receive on this device.
            </p>
        {/if}

        {#each cast.receivers as receiver (receiver.id)}
            <div
                class="flex gap-2 items-center justify-between border-t border-white/25 mt-2 pt-2"
            >
                <div>
                    <p>{receiver.name}</p>
                    <p class="text-xs">
                        {#if !receiver.here}
                            Not found right now
                        {:else if receiver.paired}
                            Paired
                        {:else}
                            New, needs a PIN
                        {/if}
                    </p>
                </div>
                <button
                    class={receiver.here
                        ? 'main-btn w-28!'
                        : 'w-28 rounded-lg border border-white/50 hover:border-white'}
                    onclick={() => start(receiver)}
                >
                    {receiver.here ? 'Cast' : 'Try anyway'}
                </button>
            </div>
        {/each}

        <div class="border-t border-white/25 mt-2 pt-2">
            {#if typingAddress}
                <form class="flex gap-2 items-center" onsubmit={submitAddress}>
                    <input
                        class="input"
                        type="text"
                        placeholder="Address, such as 192.168.1.20"
                        aria-label="Address"
                        bind:value={address}
                        oninput={() => (addressWrong = false)}
                    />
                    <button class="main-btn w-28! shrink-0" type="submit">
                        Cast
                    </button>
                </form>
                <p class="text-xs mt-1" aria-live="polite">
                    {addressWrong
                        ? "That isn't an address. The phone or TV shows it."
                        : ''}
                </p>
            {:else}
                <button class="underline" onclick={() => (typingAddress = true)}>
                    Type an address instead
                </button>
            {/if}
        </div>
    {/if}
</div>
