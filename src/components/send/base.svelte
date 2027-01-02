<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import {
        linkProblem,
        linkState,
        sendLink,
        startLink,
    } from '../../stores/link';
    import Compose from './compose.svelte';
    import Devices from './devices.svelte';
    import Items from './items.svelte';
    import Pairing from './pairing.svelte';

    // Kept here, so that someone who wants to pair doesn't make it disappear.
    let text = $state('');

    onMount(async () => {
        if (!$linkState) await startLink();
        if (!$linkProblem) await sendLink({ do: 'look', on: true });
    });
    onDestroy(() => {
        if ($linkState) sendLink({ do: 'look', on: false });
    });
</script>

<main>
    <p class="mt-8 mb-2 text-center text-2xl">Send</p>

    <div class="px-4 pb-4">
        {#if $linkState}
            {#if $linkState.problem}
                <p class="bg-accent rounded-sm p-4 mb-4 text-red-400">
                    {$linkState.problem}
                </p>
            {/if}
            <div class="grid gap-4 sm:grid-cols-[14rem_minmax(0,1fr)] mb-4">
                <Devices link={$linkState} />
                {#if $linkState.pairing}
                    <Pairing pairing={$linkState.pairing} />
                {:else}
                    <Compose link={$linkState} bind:text />
                {/if}
            </div>
            <Items folder={$linkState.folder} />
        {:else if $linkProblem}
            <div class="bg-accent rounded-sm p-4">
                <p class="mb-4">{$linkProblem}</p>
                <button class="main-btn" onclick={startLink}>Try Again</button>
            </div>
        {:else}
            <p class="text-center">Starting…</p>
        {/if}
    </div>
</main>
