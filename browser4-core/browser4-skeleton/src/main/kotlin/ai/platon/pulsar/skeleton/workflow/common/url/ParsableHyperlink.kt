package ai.platon.pulsar.skeleton.workflow.common.url

import ai.platon.pulsar.common.urls.Hyperlink
import ai.platon.pulsar.core.api.WebPage
import ai.platon.pulsar.dom.FeaturedDocument
import ai.platon.pulsar.skeleton.event.PageEventHandlers
import ai.platon.pulsar.skeleton.event.impl.DefaultPageEventHandlers
import java.util.function.BiConsumer

/**
 * A hyperlink that contains a `onParse` event handler. The `onParse` event handler
 * will be called when the page is parsed.
 *
 * The load options and the address are **fields**, never text appended to [url]: a caller that
 * writes `"$url -requireNotBlank '#id'"` hands the whole string to the url parser, which treats
 * `#` as a fragment and drops the option's value with everything after it.
 * */
open class ParsableHyperlink(
    /**
     * The url of this hyperlink
     * */
    url: String,
    /**
     * The additional load options, which are parsed as argv and therefore keep a literal `#`.
     * */
    args: String?,
    /**
     * The address to open, when it differs from [url] (the url is the normalized identity).
     * */
    href: String?,
    /**
     * A event handler that will be called when the page is parsed.
     * */
    val onParse: (WebPage, FeaturedDocument) -> Any?
): Hyperlink(url, "", args = withParseOption(args), href = href), ListenableUrl {

    /**
     * Constructor without load options, kept for the callers that only carry a url.
     * */
    constructor(url: String, onParse: (WebPage, FeaturedDocument) -> Any?):
            this(url, null, null, onParse)

    /**
     * Java compatible constructor
     * */
    constructor(url: String, onParse: BiConsumer<WebPage, FeaturedDocument>):
            this(url, null, null, { page, document -> onParse.accept(page, document) })

    /**
     * The PageEvent handlers of this hyperlink.
     * */
    override var eventHandlers: PageEventHandlers = DefaultPageEventHandlers().also {
        it.loadEventHandlers.onHTMLDocumentParsed.addLast { page, document ->
            onParse(page, document)
        }
    }
}

/**
 * [args] plus the `-parse` marker the on-parse callback depends on.
 *
 * `-parse` is what makes the load parse the document at all, so it is never replaced by the
 * caller's options — only followed by them.
 * */
private fun withParseOption(args: String?): String =
    listOfNotNull("-parse", args?.trim()?.takeIf { it.isNotEmpty() }).joinToString(" ")
