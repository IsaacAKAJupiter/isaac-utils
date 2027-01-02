<script lang="ts">
    import { getCurrentWebview } from '@tauri-apps/api/webview';
    import { open } from '@tauri-apps/plugin-dialog';
    import { onMount } from 'svelte';
    import { linkChosen, sendLink, type LinkState } from '../../stores/link';

    let { link, text = $bindable() }: { link: LinkState; text: string } =
        $props();

    let empty = $state(false);
    let confirming = $state<string | null>(null);
    let dragging = $state(false);

    let device = $derived(link.devices.find((d) => d.id === $linkChosen));

    onMount(() => {
        // The page itself only sees the content of dropped files, and not where they are.
        const unlisten = getCurrentWebview().onDragDropEvent(({ payload }) => {
            dragging = payload.type === 'enter' || payload.type === 'over';
            if (payload.type === 'drop') sendFiles(payload.paths);
        });
        return () => unlisten.then((stop) => stop());
    });

    function sendFiles(paths: string[]) {
        if (!device?.paired || !paths.length) return;
        sendLink({ do: 'sendFiles', to: device.id, paths });
    }

    async function pick(directory: boolean) {
        sendFiles((await open({ multiple: true, directory })) ?? []);
    }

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

<div
    class="bg-accent rounded-sm p-4 outline-2 -outline-offset-2 {dragging &&
    device?.paired
        ? 'outline-primary'
        : 'outline-transparent'}"
>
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
            rows="5"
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

        <div class="border-t border-white/25 mt-3 pt-3">
            <p>
                {dragging
                    ? `Let go to send to ${device.name}`
                    : 'Or drop files and folders here'}
            </p>
            <div class="text-sm mt-1 flex flex-wrap gap-4">
                <button class="underline" onclick={() => pick(false)}>
                    Choose files
                </button>
                <button class="underline" onclick={() => pick(true)}>
                    Choose folders
                </button>
            </div>
        </div>

        {#if device.camera}
            <div class="border-t border-white/25 mt-3 pt-3">
                <button
                    class="underline text-sm"
                    onclick={() => {
                        if (device) sendLink({ do: 'askPicture', to: device.id });
                    }}
                >
                    Ask for a picture
                </button>
                <p class="text-xs mt-1">
                    {device.name} shows a notification. The picture you take there
                    goes to this computer's clipboard.
                </p>
            </div>
        {/if}

        <label class="text-xs flex items-center gap-2 mt-4">
            <input
                class="checkbox"
                type="checkbox"
                checked={device.alwaysAccept}
                onchange={(e) => {
                    const on = e.currentTarget.checked;
                    if (device) sendLink({ do: 'alwaysAccept', id: device.id, on });
                }}
            />
            Always accept files from {device.name}
        </label>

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
