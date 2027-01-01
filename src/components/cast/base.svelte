<script lang="ts">
    import { onMount } from 'svelte';
    import {
        castProblem,
        castState,
        startCastProgram,
    } from '../../stores/cast';
    import Receivers from './receivers.svelte';
    import Source from './source.svelte';
    import Status from './status.svelte';

    onMount(() => {
        if (!$castState) startCastProgram();
    });
</script>

<main>
    <p class="mt-8 mb-2 text-center text-2xl">Cast</p>

    <div class="px-4 pb-4">
        {#if $castState}
            <Status cast={$castState} />
            <Source cast={$castState} />
            <Receivers cast={$castState} />
        {:else if $castProblem}
            <div class="bg-accent rounded-sm p-4">
                <p class="mb-4">{$castProblem}</p>
                <button class="main-btn" onclick={startCastProgram}>
                    Try Again
                </button>
            </div>
        {:else}
            <p class="text-center">Starting…</p>
        {/if}
    </div>
</main>
