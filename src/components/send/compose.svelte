<script lang="ts">
    import { linkChosen, sendLink, type LinkState } from '../../stores/link';

    let { link, text = $bindable() }: { link: LinkState; text: string } =
        $props();

    let empty = $state(false);
    let confirming = $state<string | null>(null);

    let device = $derived(link.devices.find((d) => d.id === $linkChosen));

    function pair() {
        if (!device) return;
        const { id, name, address } = device;
        sendLink({ do: 'pair', id, name, address });
    }

    function send() {
        if (!device) return;
        empty = !text.trim();
        if (empty) return;
        sendLink({ do: 'sendText', to: device.id, text });
        text = '';
    }

    function onKeydown(event: KeyboardEvent) {
        if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) send();
    }
</script>

<div class="bg-accent rounded-sm p-4">
    {#if link.message}
        <p class="mb-4 text-red-400" aria-live="polite">{link.message}</p>
    {/if}

    {#if !device}
        <p>Pick a device to send to.</p>
    {:else if !device.paired}
        <p>{device.name} is new.</p>
        <p class="text-xs mt-1 mb-4">
            Pair with it once, using a PIN that it shows. After that, everything
            you send is encrypted.
        </p>
        <button class="main-btn" onclick={pair}>Pair</button>
    {:else}
        <label for="send-text">Send to {device.name}</label>
        <textarea
            id="send-text"
            class="input mt-2"
            rows="6"
            placeholder="Type or paste text"
            aria-describedby="send-text-note"
            bind:value={text}
            oninput={() => (empty = false)}
            onkeydown={onKeydown}
        ></textarea>
        <div class="flex gap-2 items-start justify-between mt-1">
            <p id="send-text-note" class="text-xs" aria-live="polite">
                {empty ? 'There is no text yet.' : 'Ctrl+Enter sends it too.'}
            </p>
            <button class="main-btn w-28! shrink-0" onclick={send}>Send</button>
        </div>

        <div class="text-xs mt-4 flex flex-wrap gap-4">
            {#if confirming === device.id}
                <p>Forget {device.name}? It needs a PIN again after that.</p>
                <button
                    class="underline"
                    onclick={() => {
                        if (device) sendLink({ do: 'forget', id: device.id });
                        confirming = null;
                    }}
                >
                    Forget
                </button>
                <button class="underline" onclick={() => (confirming = null)}>
                    Keep
                </button>
            {:else}
                <button class="underline" onclick={pair}>Pair again</button>
                <button
                    class="underline"
                    onclick={() => (confirming = device?.id ?? null)}
                >
                    Forget this device
                </button>
            {/if}
        </div>
    {/if}
</div>
