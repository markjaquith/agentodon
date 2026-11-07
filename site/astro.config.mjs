import { defineConfig } from "astro/config"

export default defineConfig({
	site: "https://markjaquith.github.io",
	base: "/agentodon",
	output: "static",
	trailingSlash: "always",
})
