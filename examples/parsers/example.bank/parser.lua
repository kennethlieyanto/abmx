-- Synthetic example: the smallest useful mail parser.
--
-- Copy this directory to test the corpus without real bank mail. The fixture is
-- a single `.eml` whose body contains these four label blocks.

function meta()
    return {
        bank = "example",
        currency = "USD",
        tz = "UTC",
        offset = "+00:00",
        number = "en",
        kind = "purchase",
        labels = { "Amount", "Merchant", "Transaction Date", "Status" },
        api = 2,
        version = 1,
    }
end

---@param ctx AbmxMailCtx
function parse_mail(ctx)
    local status = ctx:text_in("Status")
    local mapped = "unknown"
    if status == "Successful" then mapped = "settled"
    elseif status == "Failed" then mapped = "failed" end

    return {
        amount = ctx:money_regex_in("Amount", [=[\d[0-9.,]*]=], "en"),
        occurred_at = ctx:datetime_in("Transaction Date", { "%d %b %Y %H:%M:%S" }, "en"),
        counterparty = ctx:text_in("Merchant"),
        status = mapped,
    }
end
