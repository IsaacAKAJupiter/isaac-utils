<script>
    /** @type {{children?: import('svelte').Snippet}} */
    let { children } = $props();
</script>

<script module>
    import '../app.css';
</script>

{@render children?.()}
