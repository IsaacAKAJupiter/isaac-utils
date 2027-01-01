<script lang="ts">
    import { openUrl } from '@tauri-apps/plugin-opener';

    const HELP =
        'https://github.com/IsaacAKAJupiter/isaac-utils/blob/main/docs/casting-on-linux.md';
</script>

<button class="underline" onclick={() => openUrl(HELP)}>Learn more</button>
