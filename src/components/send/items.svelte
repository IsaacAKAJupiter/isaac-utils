<script lang="ts">
    import { invoke } from '@tauri-apps/api/core';
    import { open } from '@tauri-apps/plugin-dialog';
    import { revealItemInDir } from '@tauri-apps/plugin-opener';
    import { addAlert } from '../../stores/alert';
    import {
        describeFiles,
        linkItems,
        sendLink,
        type LinkItem,
    } from '../../stores/link';
    import { formatBytes } from '../../util/format';
    import { copy } from '../../util/tauri';

    let { folder }: { folder: string } = $props();

    let newestFirst = $derived($linkItems.toReversed());

    async function pickFolder() {
        const path = await open({ directory: true, defaultPath: folder });
        if (path) sendLink({ do: 'folder', path });
    }

    function copyText(item: LinkItem) {
        if (item.kind === 'text') copy(item.text, true);
    }

    async function copyPicture(item: LinkItem) {
        if (item.kind !== 'files') return;
        try {
            await invoke('c_copy_picture', { path: item.saved });
            addAlert({
                type: 'success',
                message: 'Copied the picture.',
                dismissible: true,
                timeout: 3000,
            });
        } catch (e) {
            addAlert({
                type: 'error',
                message: `The picture could not be copied: ${e}`,
                dismissible: true,
                timeout: 5000,
            });
        }
    }

    async function show(item: LinkItem) {
        if (item.kind !== 'files' || !item.saved) return;
        try {
            await revealItemInDir(item.saved);
        } catch (e) {
            console.error(e);
            addAlert({
                type: 'error',
                message: "It isn't there any more.",
                dismissible: true,
                timeout: 5000,
            });
        }
    }

    const ended = (item: LinkItem) =>
        ['done', 'failed', 'cancelled'].includes(item.status);

    function size(item: LinkItem) {
        if (item.kind !== 'files' || !(item.files || item.size)) return '';
        const count = item.files === 1 ? '1 file' : `${item.files} files`;
        const all = formatBytes(item.size, 1);
        return item.status === 'moving' || (item.status === 'paused' && item.done)
            ? `${count}, ${formatBytes(item.done, 1)} of ${all}.`
            : `${count}, ${all}.`;
    }

    function time(at: number) {
        return new Date(at).toLocaleTimeString([], { timeStyle: 'short' });
    }
</script>

<div class="bg-accent rounded-sm p-4">
    <p>Sent and received</p>
    <p class="text-xs mt-1 break-words">
        Files go to {folder}.
        <button class="underline" onclick={pickFolder}>Change</button>
    </p>
    {#if !newestFirst.length}
        <p class="text-xs mt-1">
            Nothing yet. After a restart, only what hasn't arrived is still
            here.
        </p>
    {/if}

    {#each newestFirst as item (item.id)}
        <div
            class="flex gap-4 items-start justify-between border-t border-white/25 mt-2 pt-2"
        >
            <div class="min-w-0 flex-1">
                <p
                    class="whitespace-pre-wrap break-words max-h-32 overflow-y-auto scrollbar-thin"
                >
                    {item.kind === 'text' ? item.text : describeFiles(item)}
                </p>
                <p class="text-xs mt-1">
                    {item.incoming ? 'From' : 'To'}
                    {item.name}, {time(item.at)}.
                    {size(item)}
                    {#if item.status === 'starting'}
                        Getting ready…
                    {:else if item.status === 'waiting'}
                        Waiting for {item.name} to accept it…
                    {:else if item.status === 'asking'}
                        Do you want this?
                    {:else if item.status === 'moving'}
                        {item.incoming ? 'Receiving…' : 'Sending…'}
                    {:else if item.status === 'paused'}
                        {item.incoming
                            ? `Stopped halfway. It carries on once ${item.name} is back.`
                            : `Waiting for ${item.name}. It's sent once that's back.`}
                    {:else if item.status === 'cancelled'}
                        Cancelled.
                    {:else if item.status === 'failed'}
                        <span class="text-red-400">{item.reason}</span>
                    {:else if !item.incoming}
                        It arrived.
                    {:else if item.kind === 'files' && item.picture}
                        Kept for a day.
                    {/if}
                </p>
                {#if item.kind === 'files' && (item.status === 'moving' || (item.status === 'paused' && item.done))}
                    {@render progress((item.done / (item.size || 1)) * 100)}
                {/if}
            </div>
            <div class="flex gap-4 text-sm shrink-0">
                {#if item.status === 'asking'}
                    {@render action('Accept', item, 'accept')}
                    {@render action('Decline', item, 'cancel')}
                {:else if !ended(item)}
                    {@render action('Cancel', item, 'cancel')}
                {:else}
                    {#if item.status !== 'done' && !item.incoming}
                        {@render action('Try again', item, 'again')}
                    {:else if item.kind === 'text'}
                        <button
                            class="underline"
                            onclick={() => copyText(item)}
                        >
                            Copy
                        </button>
                    {:else if item.saved}
                        {#if item.picture}
                            <button
                                class="underline"
                                onclick={() => copyPicture(item)}
                            >
                                Copy
                            </button>
                        {/if}
                        <button class="underline" onclick={() => show(item)}>
                            Show in folder
                        </button>
                    {/if}
                    {@render action('Remove', item, 'removeItem')}
                {/if}
            </div>
        </div>
    {/each}
</div>

{#snippet progress(percent: number)}
    <div
        class="h-2 mt-2 rounded-sm overflow-hidden bg-white/25"
        role="progressbar"
        aria-label="Progress"
        aria-valuemin="0"
        aria-valuemax="100"
        aria-valuenow={Math.round(percent)}
    >
        <div class="h-full bg-primary" style="width: {percent}%"></div>
    </div>
{/snippet}

{#snippet action(
    name: string,
    item: LinkItem,
    what: 'accept' | 'cancel' | 'again' | 'removeItem'
)}
    <button
        class="underline"
        onclick={() => sendLink({ do: what, id: item.id })}
    >
        {name}
    </button>
{/snippet}
