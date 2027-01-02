<script lang="ts">
    import { linkItems, sendLink, type LinkItem } from '../../stores/link';
    import { copy } from '../../util/tauri';

    let newestFirst = $derived($linkItems.toReversed());

    function again(item: LinkItem) {
        sendLink({ do: 'removeItem', id: item.id });
        sendLink({ do: 'sendText', to: item.device, text: item.text });
    }

    function time(at: number) {
        return new Date(at).toLocaleTimeString([], { timeStyle: 'short' });
    }
</script>

<div class="bg-accent rounded-sm p-4">
    <p>Sent and received</p>
    {#if !newestFirst.length}
        <p class="text-xs mt-1">
            Nothing yet. This list is empty again after Isaac Utils restarts.
        </p>
    {/if}

    {#each newestFirst as item (item.id)}
        <div
            class="flex gap-4 items-start justify-between border-t border-white/25 mt-2 pt-2"
        >
            <div class="min-w-0">
                <p
                    class="whitespace-pre-wrap break-words max-h-32 overflow-y-auto scrollbar-thin"
                >
                    {item.text}
                </p>
                <p class="text-xs mt-1">
                    {item.incoming ? 'From' : 'To'}
                    {item.name}, {time(item.at)}.
                    {#if item.status === 'sending'}
                        Sending…
                    {:else if item.status === 'failed'}
                        <span class="text-red-400">{item.reason}</span>
                    {:else if !item.incoming}
                        It arrived.
                    {/if}
                </p>
            </div>
            <div class="flex gap-4 text-sm shrink-0">
                {#if item.status === 'failed'}
                    <button class="underline" onclick={() => again(item)}>
                        Try again
                    </button>
                {:else}
                    <button
                        class="underline"
                        onclick={() => copy(item.text, true)}
                    >
                        Copy
                    </button>
                {/if}
                {#if item.status !== 'sending'}
                    <button
                        class="underline"
                        onclick={() => sendLink({ do: 'removeItem', id: item.id })}
                    >
                        Remove
                    </button>
                {/if}
            </div>
        </div>
    {/each}
</div>
