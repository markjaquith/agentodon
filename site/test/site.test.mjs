import assert from "node:assert/strict"
import { readFile, access } from "node:fs/promises"
import test from "node:test"

const html = await readFile(
	new URL("../dist/index.html", import.meta.url),
	"utf8",
)

test("the landing page has the requested copy and GitHub link", () => {
	assert.match(html, /Your agent sidebar and switcher for Rex\./)
	assert.match(html, /href="https:\/\/github\.com\/markjaquith\/agentodon"/)
	assert.match(html, /<html lang="en"/)
})

test("canonical and local assets use the GitHub Pages project path", async () => {
	assert.match(
		html,
		/rel="canonical" href="https:\/\/markjaquith\.github\.io\/agentodon\/"/,
	)
	for (const [, url] of html.matchAll(/(?:src|href)="(\/[^"\s]+)"/g)) {
		assert.ok(url.startsWith("/agentodon/"), `Incorrect base path: ${url}`)
		const relative = url.slice("/agentodon/".length)
		await access(new URL(`../dist/${relative}`, import.meta.url))
	}
})

test("the page ships no client JavaScript", () => {
	assert.doesNotMatch(html, /<script\b/)
})
