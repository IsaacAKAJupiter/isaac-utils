<script lang="ts">
    import { linkChosen, sendLink, type LinkState } from '../../stores/link';
    import { parseAddress } from '../../util/address';
    import Help from './help.svelte';

    let { link }: { link: LinkState } = $props();

    let typingAddress = $state(false);
    let address = $state('');
    let addressWrong = $state(false);

    function submitAddress(event: SubmitEvent) {
        event.preventDefault();
        const typed = parseAddress(address);
        addressWrong = !typed;
        if (!typed) return;
        sendLink({ do: 'pair', id: '', name: typed, address: typed });
        typingAddress = false;
        address = '';
    }
</script>

<div class="bg-accent rounded-sm py-4">
    <p class="px-4">Devices</p>
    {#if !link.devices.length}
        <p class="text-xs mt-1 px-4">
            Looking for devices. Open Isaac Utils there, on the same network.
        </p>
    {/if}

    <div class="mt-2">
        {#each link.devices as device (device.id)}
            <button
                class="block w-full text-left px-4 py-2 border-t border-white/25 border-l-4 hover:bg-bg {$linkChosen ===
                device.id
                    ? 'bg-bg border-l-primary'
                    : 'border-l-transparent'}"
                aria-pressed={$linkChosen === device.id}
                onclick={() => ($linkChosen = device.id)}
            >
                <p class="break-words">{device.name}</p>
                <p class="text-xs">
                    {#if !device.paired}
                        New, needs a PIN
                    {:else if device.here}
                        Here
                    {:else}
                        Not found right now
                    {/if}
                </p>
            </button>
        {/each}
    </div>

    <div class="border-t border-white/25 pt-2 px-4 text-sm">
        {#if typingAddress}
            <form onsubmit={submitAddress}>
                <input
                    class="input"
                    type="text"
                    placeholder="Such as 192.168.1.20"
                    aria-label="Address"
                    aria-describedby="send-address-wrong"
                    bind:value={address}
                    oninput={() => (addressWrong = false)}
                />
                <p
                    id="send-address-wrong"
                    class="text-xs my-1"
                    aria-live="polite"
                >
                    {addressWrong
                        ? "That isn't an address. The other device shows it on this page."
                        : ''}
                </p>
                <button class="main-btn w-28! text-base!" type="submit">
                    Connect
                </button>
            </form>
        {:else}
            <button class="underline" onclick={() => (typingAddress = true)}>
                Type an address instead
            </button>
        {/if}
    </div>

    <div class="border-t border-white/25 mt-3 pt-2 px-4 text-xs">
        <p class="break-words">
            {link.visible
                ? `Others see this computer as ${link.name}.`
                : "Hidden. New devices can't find this computer or pair with it."}
        </p>
        {#if link.addresses.length}
            <p class="mt-1">Its address: {link.addresses.join(' or ')}</p>
        {/if}
        <label class="flex items-center gap-2 mt-2">
            <input
                class="checkbox"
                type="checkbox"
                checked={link.visible}
                onchange={(e) =>
                    sendLink({ do: 'visible', on: e.currentTarget.checked })}
            />
            Let others find it
        </label>
        <Help />
    </div>
</div>
