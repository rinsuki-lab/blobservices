import { expect, test } from "@playwright/test"
import { create, toJson } from "@bufbuild/protobuf"
import { type PutBlobRefRequest, PutBlobRefRequestSchema } from "./gen/manager_pb"
import { namespace, URLS } from "./shared"

test("simple upload & download", async ({request}) => {
    const data = "hello, world!"
    const key = "simple"

    await request.put(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key}`, {
        data,
        failOnStatusCode: true,
    })

    const downloadRes = await request.get(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key}`, {
        failOnStatusCode: true,
    })
    expect(downloadRes.status()).toBe(200)
    expect(downloadRes.headers()["accept-ranges"]).toBe("bytes")
    expect(await downloadRes.text()).toStrictEqual(data)
})

test("upload to a specific store", async ({request}) => {
    const key = "specific-store"
    await request.put(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key}`, {
        params: { store: "secondary" },
        data: crypto.randomUUID(),
        failOnStatusCode: true,
    })

    const ref = await request.get(`${URLS.blobmanager}/v1/refs/${namespace}/${key}`, {
        failOnStatusCode: true,
    })
    expect((await ref.json()).locations).toMatchObject([{ storage: "secondary" }])
})

for (const store of ["missing", "readonly"]) {
    test(`reject upload to ${store} store`, async ({request}) => {
        const res = await request.put(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/reject-${store}`, {
            params: { store },
            data: "hello, world!",
        })
        expect(res.status()).toBe(400)
    })
}

test("range on an empty blob", async ({request}) => {
    const url = `${URLS.blobgateway}/v1/content/by-ref/${namespace}/empty`
    await request.put(url, { data: Buffer.alloc(0), failOnStatusCode: true })
    expect((await request.get(url)).status()).toBe(200)
    const res = await request.get(url, { headers: { Range: "bytes=0-" } })
    expect(res.status()).toBe(416)
    expect(res.headers()["content-range"]).toBe("bytes */0")
})

test("from other ref", async ({request}) => {
    const data = "hello, world!"
    const key1 = "otherref-parent"
    const key2 = "otherref-child"

    await request.put(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key1}`, {
        data,
        failOnStatusCode: true,
    })

    await request.put(`${URLS.blobmanager}/v1/refs/${namespace}/${key2}`, {
        data: toJson(PutBlobRefRequestSchema, create(PutBlobRefRequestSchema, {
            content: {
                case: "fromOtherRef",
                value: {
                    namespace: namespace,
                    key: key1,
                }
            }
        })),
        failOnStatusCode: true,
    })

    const downloadRes = await request.get(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key2}`, {
        failOnStatusCode: true,
    })
    expect(await downloadRes.text()).toStrictEqual(data)
})

test("reference attributes and metadata are inherited, replaced and cleared independently", async ({request}) => {
    const key = "ref-fields-source"
    const url = `${URLS.blobmanager}/v1/refs/${namespace}/ref-fields`
    await request.put(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key}`, {
        data: "hello, world!",
        failOnStatusCode: true,
    })

    async function update(fields: Pick<PutBlobRefRequest, "attributes" | "metadata">) {
        await request.put(url, {
            data: toJson(PutBlobRefRequestSchema, create(PutBlobRefRequestSchema, {
                content: { case: "fromOtherRef", value: { namespace, key } },
                ...fields,
            })),
            failOnStatusCode: true,
        })
        const res = await request.get(url, { failOnStatusCode: true })
        const { attributes, metadata } = await res.json()
        return { attributes, metadata }
    }

    const attributes = { nested: {}, values: [null, true, 3, {}] }
    const metadata = { label: "original" }
    expect(await update({ attributes, metadata })).toStrictEqual({ attributes, metadata })
    expect(await update({})).toStrictEqual({ attributes, metadata })
    const replacement = { nested: {} }
    expect(await update({ metadata: replacement })).toStrictEqual({ attributes, metadata: replacement })
    expect(await update({ attributes: {} })).toStrictEqual({ attributes: undefined, metadata: replacement })
    expect(await update({ metadata: {} })).toStrictEqual({ attributes: undefined, metadata: undefined })
})

test("slice", async ({request}) => {
    const data = "hello, world!"
    const key1 = "slice-parent"
    const key2 = "slice-child"

    await request.put(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key1}`, {
        data,
        failOnStatusCode: true,
    })

    await request.put(`${URLS.blobmanager}/v1/refs/${namespace}/${key2}`, {
        data: toJson(PutBlobRefRequestSchema, create(PutBlobRefRequestSchema, {
            content: {
                case: "fromBlobSlice",
                value: {
                    source: {
                        content: {
                            case: "fromOtherRef",
                            value: {
                                namespace: namespace,
                                key: key1,
                            },
                        },
                    },
                    start: 2n,
                    size: 3n,
                    hashes: {},
                }
            }
        })),
        failOnStatusCode: true,
    })

    const downloadRes = await request.get(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key2}`, {
        failOnStatusCode: true,
    })
    expect(await downloadRes.text()).toStrictEqual(data.slice(2, 5))
})

test("nested slice", async ({request}) => {
    let data = "hello, world!"
    let key = "nested-slice-parent"

    await request.put(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key}`, {
        data,
        failOnStatusCode: true,
    })

    const slices = [[2, 9], [3, 5], [1, 2]] as const
    for (const [index, [start, size]] of slices.entries()) {
        const nextKey = `nested-slice-${index}`
        await request.put(`${URLS.blobmanager}/v1/refs/${namespace}/${nextKey}`, {
            data: toJson(PutBlobRefRequestSchema, create(PutBlobRefRequestSchema, {
                content: {
                    case: "fromBlobSlice",
                    value: {
                        source: {
                            content: {
                                case: "fromOtherRef",
                                value: { namespace, key },
                            },
                        },
                        start: BigInt(start),
                        size: BigInt(size),
                        hashes: {},
                    },
                },
            })),
            failOnStatusCode: true,
        })
        key = nextKey
        data = data.slice(start, start + size)
    }

    const downloadRes = await request.get(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key}`, {
        failOnStatusCode: true,
    })
    expect(downloadRes.status()).toBe(200)
    expect(downloadRes.headers()["content-length"]).toBe(String(data.length))
    expect(await downloadRes.text()).toStrictEqual(data)

    const partial = await request.get(`${URLS.blobgateway}/v1/content/by-ref/${namespace}/${key}`, {
        headers: { Range: "bytes=1-" },
    })
    expect(partial.status()).toBe(206)
    expect(partial.headers()["content-range"]).toBe("bytes 1-1/2")
    expect(await partial.text()).toBe(data.slice(1))
})
