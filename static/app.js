'use strict'
const { h, ref, createApp } = Vue
const { call, followTheme } = window.portBridge
const { request } = window.portBridge
const app = 'reviews'
const title = 'Reviews'
const fields =
  'title description wallet:wallet amount:number:10 tags limit:number:100'
const notice =
  'A 2% developer tribute goes to lnbits@nostr.com for each paid review, rounded down to whole sats.'
const filter = ref({})
const message = ref('')
const origin = new URL(location.href).origin
const page = ref({}),
  busy = ref(false),
  error = ref(''),
  result = ref(null)
const view = ref('loading'),
  offset = ref(0)
let key, timer
const url = (id) => origin + '/ext/' + app + '/p/' + id
const card = (...children) => h('section', children)
const note = (text) => h('p', text)
const detail = (x) => h('pre', JSON.stringify(x, null, 2))
const qr = (value) =>
  h('div', { class: 'qr' }, [
    h(QrcodeVue.default, { value, size: 228, level: 'M' }),
  ])
const link = (href, label = href) =>
  button(label, () => request({ action: 'navigation.open_new_tab', url: href }))
async function run(fn) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    await fn()
  } catch (e) {
    error.value = e.message || 'Operation failed'
  } finally {
    busy.value = false
  }
}
const button = (label, fn) =>
  h(
    'button',
    { type: 'button', disabled: busy.value, onClick: () => run(fn) },
    label,
  )
const labels = {
  wallet: 'Receiving wallet',
  maxAmount: 'Maximum per payment (sats)',
  tags: 'Tags, separated by commas',
  rating: 'Rating (0–1000)',
  limit: 'Character limit (0 for unlimited)',
  amount: 'Review price (sats, 0 for free)',
  sortby: 'Sort by',
}
// The LNbits iframe disallows native form submissions. Validate every field
// explicitly before sending a JSON object through the parent bridge.
function form(spec, submit, handler, initial = {}) {
  const inputs = spec.split(' ').map((item) => {
    const [name, kind = 'text', fallback = ''] = item.split(':')
    let options =
      kind === 'wallet' ? page.value.wallets.map((w) => [w.id, w.name]) : null
    if (name === 'tag')
      options = [
        ...(submit === 'Filter' ? [['', 'All tags']] : []),
        ...(
          page.value.tags || [
            ...new Set(page.value.entries.flatMap((e) => e.tags)),
          ]
        ).map((t) => [t, t]),
      ]
    if (name === 'sortby')
      options = [
        ['created', 'Date'],
        ['name', 'Name'],
      ]
    if (name === 'direction')
      options = [
        ['desc', 'Descending'],
        ['asc', 'Ascending'],
      ]

    const attrs = {
      name,
      autocomplete: 'off',
      required:
        kind !== 'checkbox' &&
        submit !== 'Filter' &&
        !['description', 'comment', 'name', 'shop', 'subtitle'].includes(name),
      key: name + '-' + (initial[name] ?? fallback),
      onVnodeMounted: ({ el }) => {
        if (kind === 'checkbox') el.checked = initial[name] === true
        else el.value = initial[name] ?? options?.[0]?.[0] ?? fallback
      },
    }
    if (kind === 'number') {
      attrs.min = 0
      if (name === 'rating') attrs.max = 1000
    }
    const input = options
      ? h(
          'select',
          attrs,
          options.map(([id, text]) => h('option', { value: id }, text)),
        )
      : ['comment', 'tags', 'description'].includes(name)
        ? h('textarea', { ...attrs, rows: 2 })
        : h('input', { ...attrs, type: kind })
    return h('label', [
      labels[name] || name[0].toUpperCase() + name.slice(1),
      input,
    ])
  })
  return h('div', { class: 'fields' }, [
    ...inputs,
    h(
      'button',
      {
        type: 'button',
        disabled: busy.value,
        onClick: (event) => {
          const values = {}
          const controls =
            event.currentTarget.parentNode.querySelectorAll('[name]')
          for (const control of controls) {
            if (!control.reportValidity()) return
            values[control.name] =
              control.type === 'checkbox'
                ? control.checked
                : control.type === 'number'
                  ? control.valueAsNumber
                  : control.value
          }
          run(async () => {
            message.value = ''
            await handler(values)
            if (submit === 'Create' || submit === 'Publish review')
              for (const control of controls) {
                if (
                  ['title', 'description', 'comment', 'name'].includes(
                    control.name,
                  )
                )
                  control.value = ''
              }
          })
        },
      },
      submit,
    ),
  ])
}
async function reload() {
  const params = Object.entries({ ...filter.value, offset: offset.value })
    .map(([k, v]) => k + '=' + encodeURIComponent(v))
    .join('&')
  page.value = await call(
    (view.value === 'owner' ? '/dashboard' : '/view/' + key) + '?' + params,
  )
}
async function action(data) {
  const res = await call('/manage', 'POST', data)
  if (res.checkReceipt) await call('/receipt/' + res.checkReceipt)
  await reload()
  message.value = 'Updated'
}
function pager(more, step) {
  return h('div', [
    offset.value > 0 &&
      button('Previous', () => {
        offset.value = Math.max(0, offset.value - step)
        return reload()
      }),
    more &&
      button('Next', () => {
        offset.value += step
        return reload()
      }),
  ])
}
function entry(e) {
  const manage = (actionName, extra = {}) =>
    action({ action: actionName, id: e.id, ...extra })
  return h('section', { key: e.id }, [
    h('h2', e.title),
    note(e.description),
    note(e.amount ? e.amount + ' sats per review' : 'Free reviews'),
    button('Sync registry tags', () => manage('sync')),

    button(e.active ? 'Pause' : 'Resume', () => manage('toggle')),
    e.active && link(url(e.id), 'Open public page'),
    h('details', [
      h('summary', 'Share QR'),
      note(url(e.id)),
      qr(url(e.id)),
      ...e.tags.map((tag) =>
        h('p', [tag + ' · ' + url(e.id) + '?tag=' + encodeURIComponent(tag)]),
      ),
    ]),
    h('details', [
      h('summary', 'Edit listing'),
      form(fields, 'Save', (v) => manage('edit', v), e),
    ]),
    h('details', [
      h('summary', 'Wallet permissions'),
      note(notice),
      form(
        'maxAmount:number:10',
        'Authorize background spending',
        async ({ maxAmount }) => {
          const permission = await request({
            action: 'permissions.request_background_payment',
            grant: {
              walletId: e.sendWallet || e.wallet,
              maxAmount,
              destinationPolicy: 'external_allowed',
            },
          })
          if (!permission.approved)
            throw new Error('Spending permission declined')
          message.value = 'Permission granted'
        },
      ),
    ]),
  ])
}
function record(o) {
  const act = (actionName) =>
    action({ action: actionName, id: o.parent, order: o.id })
  const fee = o.tribute
  return h('article', { key: o.id }, [
    h('strong', o.title || o.id),
    note(
      [
        o.status,
        o.amount + ' ' + (o.currency || 'sats'),
        new Date(o.created * 1000).toLocaleString(),
      ].join(' · '),
    ),
    o.details && [
      note([o.details.tag, o.details.name, o.details.rating].join(' · ')),
      note(o.details.comment),
    ],
    o.status === 'paid' &&
      h('details', [
        h('summary', 'Remove review'),
        button('Confirm removal', () => act('remove')),
      ]),

    o.status === 'pending' && button('Refresh invoice', () => act('refresh')),
    o.status === 'issuing' &&
      note('Invoice creation interrupted. Check the receiving wallet.'),
    fee && [
      note('Developer tribute · ' + fee.sats + ' sats · ' + fee.status),
      fee.status === 'reserved' &&
        button('Check tribute', () => act('tribute')),
      ['failed', 'invoice unavailable'].includes(fee.status) &&
        button('Retry tribute', () => act('tribute')),
      fee.status === 'due' &&
        button('Send tribute', async () => {
          await call('/receipt/' + o.id)
          await reload()
        }),
    ],
    h('details', [h('summary', 'Details'), detail(o)]),
  ])
}
function owner() {
  const { entries, orders } = page.value
  return [
    note(notice),

    button('Refresh', reload),
    card(
      h('details', { open: !entries.length }, [
        h('summary', 'Create · ' + title),
        form(fields, 'Create', (v) =>
          action({ ...v, action: 'create', origin }),
        ),
      ]),
    ),
    h('div', { class: 'columns' }, [
      h('div', entries.map(entry)),
      card(
        h('h2', 'Activity'),
        form(
          'tag search sortby direction',
          'Filter',
          async (v) => {
            filter.value = v
            offset.value = 0
            await reload()
          },
          filter.value,
        ),
        ...orders.map(record),
      ),
    ]),
    pager(entries.length === 25 || orders.length === 25, 25),
  ]
}
async function poll() {
  clearTimeout(timer)
  const status = await call('/receipt/' + key)
  page.value = status
  if (['pending', 'reserved'].includes(status.status))
    timer = setTimeout(() => run(poll), 3000)
}
async function order(values, product = key) {
  result.value = await call('/submit/' + product, 'POST', {
    ...values,
    expected: page.value.amount,
  })
  if (result.value.published) {
    offset.value = 0
    await reload()
    message.value = 'Review published'
    return
  }
  key = result.value.id
  view.value = 'receipt'
  page.value = { status: 'pending' }
  await poll()
  await request({
    action: 'navigation.replace',
    path: '/ext/' + app + '/r/' + key,
  })
}
function receipt() {
  const s = page.value
  const invoice = s.pr || result.value?.pr
  return card(
    h('h2', s.status || 'Checking payment'),
    s.title && note(s.title),
    s.status === 'pending' && [
      invoice &&
        (invoice.startsWith('https://')
          ? link(invoice, 'Open checkout')
          : [
              qr(invoice),
              h('details', [h('summary', 'Invoice'), note(invoice)]),
            ]),
      button('Check payment', poll),
    ],
    s.confirmation && h('h2', s.confirmation),
    note('Keep this receipt link private.'),
    note(origin + '/ext/' + app + '/r/' + key),
    s.status === 'paid' && note('Review published'),
  )
}
function rating(value) {
  const stars = Math.round(value / 200)
  return h(
    'span',
    { class: 'stars' },
    '★'.repeat(stars) +
      '☆'.repeat(5 - stars) +
      ' ' +
      (value / 200).toFixed(1) +
      ' / 5',
  )
}
function customerPage() {
  const p = page.value
  return [
    h('h2', p.title),
    note(p.description),
    h('div', { class: 'columns' }, [
      card(
        h('h2', 'Reviews'),
        rating(p.average),
        note((p.count || 0) + ' ratings'),
        form(
          'tag search sortby direction',
          'Filter',
          async (v) => {
            filter.value = v
            offset.value = 0
            await reload()
          },
          filter.value,
        ),
        ...p.reviews.map((r) =>
          h('article', [
            h('strong', r.name || 'Anonymous'),
            note(r.tag),
            rating(r.rating),
            note(r.comment),
          ]),
        ),
        pager(offset.value + p.reviews.length < p.total, 10),
      ),
      h('div', [
        card(
          h('h2', 'Write a review'),
          note(p.amount ? p.amount + ' sats' : 'Free'),
          p.limit > 0 && note('Comment limit · ' + p.limit + ' characters'),
          form(
            'name tag rating:number:500 comment',
            p.amount === 0 ? 'Publish review' : 'Create invoice',
            order,
            { tag: filter.value.tag || p.tags[0] },
          ),
        ),
        card(
          h('h2', 'Ratings by tag'),
          ...(p.stats || []).map((group) =>
            h('article', [
              h('strong', group.tag + ' (' + group.count + ')'),
              note(''),
              rating(group.average),
            ]),
          ),
        ),
      ]),
    ]),
  ]
}
createApp({
  render: () =>
    h('main', [
      h('small', 'LNbits · Development build'),
      h('h1', title),
      message.value && h('p', { role: 'status' }, message.value),
      error.value && h('aside', { role: 'alert' }, error.value),
      view.value === 'loading'
        ? note('Connecting…')
        : view.value === 'owner'
          ? owner()
          : view.value === 'receipt'
            ? receipt()
            : customerPage(),
    ]),
})
  .use(Quasar)
  .mount('#app')
run(async () => {
  const context = await followTheme()
  key = context.routeParams?.receipt || context.routeParams?.id
  if (context.public && context.routeParams?.receipt) {
    view.value = 'receipt'
    await poll()
    return
  }
  const tag = context.query?.tag
  if (tag) filter.value = { tag }
  page.value = await call(
    context.public
      ? '/view/' + key + (tag ? '?tag=' + encodeURIComponent(tag) : '')
      : '/dashboard',
  )
  view.value = context.public ? 'public' : 'owner'
})
