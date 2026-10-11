"""WZAUDIT: complete independent expectations for generation, trees and state traces."""

from collections import Counter, OrderedDict
from functools import lru_cache
from itertools import combinations, permutations, product
import math

from comparison_inputs import integer, materialize, strict

IDS = (39, 40, 46, 51, 78, 90, 98, 100, 102, 104, 146, 207, 242, 295, 743, 853, 1046)
REQUIRED_HELPERS = {
    39: {"collect_sums"}, 40: {"collect_single_use"}, 46: {"collect_permutations"},
    51: {"place", "render", "render_row"}, 78: {"extend"},
    98: {"within", "leaf", "node", "from_sorted", "chain"},
    104: {"max_depth_by_levels", "push_present", "from_level_order", "node_at", "leaf",
          "left_chain", "zigzag", "perfect", "scrambled"},
    146: {"unlink", "link_front", "get", "put"}, 242: {"letter_index"},
    295: {"inner", "add_num", "find_median"}, 743: {"shortest_times"},
}
REQUIRED_STRUCTS = {51: {"Search"}, 98: {"Node"}, 100: {"Tree"}, 102: {"Tree"},
                    104: {"TreeNode"}, 146: {"Node", "LruCache"}, 295: {"MedianFinder"}}
NATIVE_INPUTS = {
    39: ([4, 2, 3, 6, 7], 7), 40: ([7, 10, 1, 2, 7, 6, 1, 5], 8),
    46: ([3, 1, 2, 3], 0), 51: ([], 4), 78: ([3, 1, 2, 3], 0), 90: ([3, 1, 2, 2], 0),
    98: ([3, 1, 2, 1, 1, 1, 3], 0),
    100: ([3, 1, 1, 1, 2, 1, 3, 3, 1, 1, 1, 2, 1, 3], 0),
    102: ([7, 1, 3, 1, 9, 1, 20, 0, 0, 1, 15, 1, 7], 0),
    104: ([7, 1, 3, 1, 9, 1, 20, 0, 0, 1, 15, 1, 7], 0),
    146: ([9, 0, 1, 1, 0, 2, 2, 1, 1, 0, 3, 3, 1, 2, 0, 4, 4, 1, 1, 1, 3, 1, 4], 2),
    207: ([1, 1, 0], 2),
    242: ([7, 97, 110, 97, 103, 114, 97, 109, 7, 110, 97, 103, 97, 114, 97, 109], 0),
    295: ([5, 0, 1, 0, 2, 1, 0, 3, 1], 0),
    743: ([4, 3, 2, 1, 1, 2, 3, 1, 3, 4, 1], 2),
    853: ([5, 10, 8, 0, 5, 3, 2, 4, 1, 1, 3], 12),
    1046: ([6, 2, 7, 4, 1, 8, 1], 0),
}


def vector(values, cursor):
    if cursor >= len(values):
        raise ValueError("missing vector count")
    size = integer(values[cursor], "vector count")
    cursor += 1
    if size < 0 or size > len(values) - cursor:
        raise ValueError("invalid vector count")
    return values[cursor:cursor + size], cursor + size


def tree(values, cursor):
    if cursor >= len(values):
        raise ValueError("missing tree slot count")
    size = integer(values[cursor], "tree slot count")
    cursor += 1
    if size < 0 or size > len(values) - cursor:
        raise ValueError("invalid tree slot count")
    slots, nodes, available = [], [], 1
    for _ in range(size):
        if not available or cursor >= len(values):
            raise ValueError("orphan or missing tree slot")
        tag = values[cursor]
        cursor += 1
        available -= 1
        if tag == 0:
            slots.append(None)
        elif tag == 1 and cursor < len(values):
            slots.append(len(nodes))
            nodes.append([values[cursor], None, None])
            cursor += 1
            available += 2
        else:
            raise ValueError("invalid tree tag or missing label")
    if size and (slots[0] is None or slots[-1] is None):
        raise ValueError("tree root and last canonical slot must be present")
    for index, node in enumerate(nodes):
        node[1:] = [slots[child] if child < size else None for child in (2 * index + 1, 2 * index + 2)]
    return nodes, cursor


def decode_input(problem, numbers):
    if type(problem) is not int or problem not in IDS or not isinstance(numbers, list):
        raise ValueError("unknown problem or invalid payload")
    for value in numbers:
        integer(value, "payload value")
    if problem == 51:
        if numbers:
            raise ValueError("queen problem has no payload")
        return ()
    if problem in (98, 100, 102, 104):
        first, cursor = tree(numbers, 0)
        data = (first,)
        if problem == 100:
            second, cursor = tree(numbers, cursor)
            data = (first, second)
    elif problem in (146, 295):
        if not numbers or numbers[0] < 0:
            raise ValueError("missing command count")
        commands, cursor = [], 1
        for _ in range(numbers[0]):
            if cursor >= len(numbers):
                raise ValueError("missing command")
            opcode = numbers[cursor]
            cursor += 1
            if opcode not in (0, 1):
                raise ValueError("unknown command opcode")
            arguments = (2 if problem == 146 else 1) if opcode == 0 else (1 if problem == 146 else 0)
            if cursor + arguments > len(numbers):
                raise ValueError("missing command argument")
            commands.append((opcode, *numbers[cursor:cursor + arguments]))
            cursor += arguments
        data = (commands,)
    elif problem in (207, 743):
        cursor = 0
        extra = ()
        if problem == 743:
            if not numbers:
                raise ValueError("missing network node count")
            extra, cursor = (numbers[0],), 1
        if cursor >= len(numbers) or numbers[cursor] < 0:
            raise ValueError("missing edge count")
        size, cursor = numbers[cursor], cursor + 1
        width = 3 if problem == 743 else 2
        if size * width != len(numbers) - cursor:
            raise ValueError("invalid edge framing")
        edges = [tuple(numbers[i:i + width]) for i in range(cursor, len(numbers), width)]
        return (edges, *extra)
    else:
        first, cursor = vector(numbers, 0)
        data = (first,)
        if problem == 242:
            second, cursor = vector(numbers, cursor)
            data = (first, second)
        elif problem == 853:
            if len(numbers) - cursor != len(first):
                raise ValueError("position/speed lengths differ")
            data, cursor = (first, numbers[cursor:]), len(numbers)
    if cursor != len(numbers):
        raise ValueError("trailing payload values")
    return data


def combination_count(values, target):
    count = [1] + [0] * target
    for value in values:
        for total in range(value, target + 1):
            count[total] += count[total - value]
    return count[target]


def validate_input(problem, numbers, parameter, original=True):
    integer(parameter, "parameter")
    if original is not True:
        raise ValueError("this family declares only primary-domain cases")
    data = decode_input(problem, numbers)
    if problem not in (39, 40, 51, 146, 207, 743, 853) and parameter != 0:
        raise ValueError("unused parameter must be zero")
    if problem in (39, 40, 46, 78, 90, 1046):
        values = data[0]
        size, low, high = {39: (30, 2, 40), 40: (100, 1, 50), 46: (6, -10, 10),
                           78: (10, -10, 10), 90: (10, -10, 10), 1046: (30, 1, 1000)}[problem]
        if not 1 <= len(values) <= size or any(not low <= v <= high for v in values):
            raise ValueError("vector violates original bounds")
        if problem in (39, 46, 78) and len(set(values)) != len(values):
            raise ValueError("original input requires distinct values")
        if problem in (39, 40) and not 1 <= parameter <= (40 if problem == 39 else 30):
            raise ValueError("target violates original bounds")
        if problem == 39 and combination_count(values, parameter) >= 150:
            raise ValueError("original answer count must be strictly below150")
    elif problem == 51:
        if not 1 <= parameter <= 9:
            raise ValueError("queen size violates original bounds")
    elif problem in (98, 100, 102, 104):
        low, high, minimum, maximum = {98: (-2147483648, 2147483647, 1, 10000),
                                       100: (-10000, 10000, 0, 100),
                                       102: (-1000, 1000, 0, 2000),
                                       104: (-100, 100, 0, 10000)}[problem]
        if any(not minimum <= len(nodes) <= maximum or any(not low <= v <= high for v, _, _ in nodes) for nodes in data):
            raise ValueError("tree violates original node or label bounds")
    elif problem in (146, 295):
        commands = data[0]
        if len(commands) > (200000 if problem == 146 else 50000):
            raise ValueError("command count violates original maximum")
        if problem == 146:
            if not 1 <= parameter <= 3000 or any(not 0 <= row[1] <= 10000 or (row[0] == 0 and not 0 <= row[2] <= 100000) for row in commands):
                raise ValueError("cache capacity/key/value violates original bounds")
        else:
            inserted = False
            for row in commands:
                if row[0] == 0:
                    if not -100000 <= row[1] <= 100000:
                        raise ValueError("median value violates original bounds")
                    inserted = True
                elif not inserted:
                    raise ValueError("primary median query must be nonempty")
    elif problem == 207:
        edges = data[0]
        if not 1 <= parameter <= 2000 or len(edges) > 5000 or len(set(edges)) != len(edges) or any(not 0 <= v < parameter for edge in edges for v in edge):
            raise ValueError("course graph violates original bounds or uniqueness")
    elif problem == 242:
        if any(not 1 <= len(s) <= 50000 or any(not 97 <= c <= 122 for c in s) for s in data):
            raise ValueError("anagram input requires nonempty bounded lowercase strings")
    elif problem == 743:
        edges, nodes = data
        if not 1 <= parameter <= nodes <= 100 or not 1 <= len(edges) <= 6000:
            raise ValueError("network node/edge/source violates original bounds")
        if len({(u, v) for u, v, _ in edges}) != len(edges) or any(u == v or not 1 <= u <= nodes or not 1 <= v <= nodes or not 0 <= w <= 100 for u, v, w in edges):
            raise ValueError("network endpoint/weight/self-loop/unique-pair promise violated")
    elif problem == 853:
        positions, speeds = data
        if not 1 <= len(positions) <= 100000 or not 1 <= parameter <= 1000000 or len(set(positions)) != len(positions) or any(not 0 <= p < parameter for p in positions) or any(not 1 <= v <= 1000000 for v in speeds):
            raise ValueError("fleet input violates original bounds or position uniqueness")
    return data


def frequency_sums(values, target, single_use):
    frequencies = Counter(values)
    choices = sorted(frequencies)
    answer = []

    def visit(index, remaining, counts):
        if index == len(choices):
            if remaining == 0:
                answer.append(tuple(v for v, count in zip(choices, counts) for _ in range(count)))
            return
        value = choices[index]
        bound = min(remaining // value, frequencies[value]) if single_use else remaining // value
        for count in range(bound + 1):
            visit(index + 1, remaining - count * value, [*counts, count])

    visit(0, target, [])
    return answer


@lru_cache(maxsize=9)
def queen_boards(size):
    answer = []
    for columns in permutations(range(size)):
        if len({r + c for r, c in enumerate(columns)}) == size and len({r - c for r, c in enumerate(columns)}) == size:
            answer.append(tuple(tuple(81 if column == c else 46 for column in range(size)) for c in columns))
    return tuple(answer)


def inorder(nodes):
    work, current, answer = [], 0 if nodes else None, []
    while work or current is not None:
        if current is not None:
            work.append(current)
            current = nodes[current][1]
        else:
            current = work.pop()
            answer.append(nodes[current][0])
            current = nodes[current][2]
    return answer


def paths(nodes):
    if not nodes:
        return []
    answer, work = [], [(0, "")]
    while work:
        index, path = work.pop()
        if index is None:
            answer.append((path, None))
        else:
            value, left, right = nodes[index]
            answer.append((path, value))
            work.extend(((right, path + "R"), (left, path + "L")))
    return answer


def course_cycle(edges, size):
    outgoing = [[] for _ in range(size)]
    for after, before in edges:
        outgoing[before].append(after)
    colors = [0] * size
    for root in range(size):
        if colors[root]:
            continue
        colors[root] = 1
        work = [(root, iter(outgoing[root]))]
        while work:
            node, children = work[-1]
            child = next(children, None)
            if child is None:
                colors[node] = 2
                work.pop()
            elif colors[child] == 1:
                return True
            elif colors[child] == 0:
                colors[child] = 1
                work.append((child, iter(outgoing[child])))
    return False


def trace_medians(commands):
    coordinates = sorted({row[1] for row in commands if row[0] == 0})
    indices = {value:index + 1 for index,value in enumerate(coordinates)}
    frequencies = [0] * (len(coordinates) + 1)
    total, answer = 0, []

    def ranked(rank):
        index, step = 0, 1 << len(coordinates).bit_length()
        while step:
            trial = index + step
            if trial < len(frequencies) and frequencies[trial] < rank:
                rank -= frequencies[trial]
                index = trial
            step >>= 1
        return coordinates[index]

    for command in commands:
        if command[0] == 0:
            total += 1
            index = indices[command[1]]
            while index < len(frequencies):
                frequencies[index] += 1
                index += index & -index
            answer.append(None)
        else:
            answer.append(ranked((total + 1) // 2) + ranked((total + 2) // 2))
    return answer


def expected(problem, numbers, parameter, analytic=None):
    if analytic is not None:
        raise ValueError("this family has no analytic bypass")
    data = decode_input(problem, numbers)
    if problem in (39, 40):
        return frequency_sums(data[0], parameter, problem == 40)
    if problem == 46:
        answer=[]
        for rank in range(math.factorial(len(data[0]))):
            available, row = sorted(data[0]), []
            for remaining in range(len(available), 0, -1):
                step = math.factorial(remaining - 1)
                digit, rank = divmod(rank, step)
                row.append(available.pop(digit))
            answer.append(tuple(row))
        return answer
    if problem in (78, 90):
        return sorted({tuple(sorted(v for i,v in enumerate(data[0]) if mask & (1 << i))) for mask in range(1 << len(data[0]))})
    if problem == 51:
        return queen_boards(parameter)
    if problem == 98:
        values=inorder(data[0])
        return all(a < b for a,b in zip(values,values[1:]))
    if problem == 100:
        return paths(data[0]) == paths(data[1])
    if problem in (102, 104):
        nodes=data[0]
        levels, work = [], [(0,0)] if nodes else []
        for index, depth in work:
            if depth == len(levels):
                levels.append([])
            value,left,right=nodes[index]
            levels[depth].append(value)
            work.extend((child,depth+1) for child in (left,right) if child is not None)
        return levels if problem==102 else len(levels)
    if problem == 146:
        cache, answer = OrderedDict(), []
        for command in data[0]:
            opcode, key = command[:2]
            if opcode == 0:
                cache[key] = command[2]
                cache.move_to_end(key)
                if len(cache)>parameter:
                    cache.popitem(last=False)
                answer.append(None)
            else:
                answer.append(cache.get(key,-1))
                if key in cache:
                    cache.move_to_end(key)
        return answer
    if problem == 207:
        return not course_cycle(data[0],parameter)
    if problem == 242:
        return sorted(data[0])==sorted(data[1])
    if problem == 295:
        return trace_medians(data[0])
    if problem == 743:
        edges,size=data
        distance=[[math.inf]*size for _ in range(size)]
        for i in range(size):
            distance[i][i]=0
        for u,v,w in edges:
            distance[u-1][v-1]=w
        for k in range(size):
            for i in range(size):
                if distance[i][k] != math.inf:
                    for j in range(size):
                        distance[i][j]=min(distance[i][j],distance[i][k]+distance[k][j])
        answer=max(distance[parameter-1])
        return -1 if answer==math.inf else int(answer)
    if problem == 853:
        latest, count = None, 0
        for position,speed in sorted(zip(*data),reverse=True):
            arrival=(parameter-position,speed)
            if latest is None or arrival[0]*latest[1]>latest[0]*arrival[1]:
                latest=arrival
                count+=1
        return count
    if problem == 1046:
        weights=Counter(data[0])
        left=len(data[0])
        while left>1:
            first=next(v for v in range(1000,0,-1) if weights[v])
            weights[first]-=1
            second=next(v for v in range(first,0,-1) if weights[v])
            weights[second]-=1
            left-=2
            if first!=second:
                weights[first-second]+=1
                left+=1
        return next((v for v in range(1,1001) if weights[v]),0)
    raise ValueError("unknown structured expectation")


def nested_rows(output):
    if not output or output[0]<0:
        raise ValueError("missing returned row count")
    cursor, rows = 1, []
    for _ in range(output[0]):
        row,cursor=vector(output,cursor)
        rows.append(tuple(row))
    if cursor!=len(output):
        raise ValueError("trailing returned rows")
    return rows


def validate_output(problem,numbers,parameter,output,*,original=True,analytic=None):
    if original is not True or not isinstance(output,list) or any(type(v) is not int for v in output):
        raise ValueError("only strict integer primary outputs are admitted")
    want=expected(problem,numbers,parameter,analytic)
    if problem in (39,40,46,78,90,102):
        rows=nested_rows(output)
        if problem in (39,40,78,90):
            rows=[tuple(sorted(row)) for row in rows]
        if (rows if problem==102 else sorted(rows)) != (list(map(tuple,want)) if problem==102 else sorted(want)):
            raise ValueError("wrong complete rows, ordering or multiplicity")
    elif problem==51:
        if not output or output[0]<0:
            raise ValueError("missing board count")
        cursor,boards=1,[]
        for _ in range(output[0]):
            if cursor>=len(output) or output[cursor]!=parameter:
                raise ValueError("wrong board row count")
            cursor+=1
            board=[]
            for _ in range(parameter):
                row,cursor=vector(output,cursor)
                if len(row)!=parameter or any(v not in (46,81) for v in row):
                    raise ValueError("invalid complete queen row")
                board.append(tuple(row))
            boards.append(tuple(board))
        if cursor!=len(output) or sorted(boards)!=sorted(want):
            raise ValueError("wrong complete queen boards or multiplicity")
    elif problem in (146,295):
        if not output or output[0]!=len(want):
            raise ValueError("wrong returned operation count")
        cursor=1
        for value in want:
            fields=[0] if value is None else [1,value]
            if output[cursor:cursor+len(fields)]!=fields:
                raise ValueError("wrong complete void/query trace")
            cursor+=len(fields)
        if cursor!=len(output):
            raise ValueError("trailing command results")
    elif output != [int(want)]:
        raise ValueError("wrong scalar or Boolean answer")


def cases(document):
    strict(document,{"tag","schema","family","cases","small_domains","maximum_domains","native_diagnostics"},"structured cases")
    if document['tag']!='WZAUDIT' or type(document['schema']) is not int or document['schema']!=1 or document['family']!='structured-algorithms':
        raise ValueError("unsupported structured inventory")
    for key in ('small_domains','maximum_domains'):
        if document[key]!=list(IDS) or any(type(v) is not int for v in document[key]):
            raise ValueError("generated domains must name exact family")
    if not isinstance(document['cases'],list) or document['native_diagnostics']!=[f'lc{v}-native-primary-example' for v in IDS]:
        raise ValueError("invalid cases or fixed native inventory")
    answer,names=[],set()
    for row in document['cases']:
        strict(row,{'name','problem','domain','parameter','input'},'structured case')
        if not isinstance(row['name'],str) or not row['name'] or row['name'] in names or row['domain']!='original':
            raise ValueError("invalid primary case identity")
        values=materialize(row['input'])
        validate_input(row['problem'],values,row['parameter'])
        names.add(row['name'])
        answer.append(dict(row,numbers=values,analytic=None,native_diagnostic=row['name'] in document['native_diagnostics']))
    by_name={r['name']:r for r in answer}
    for ident,(values,parameter) in NATIVE_INPUTS.items():
        row=by_name.get(f'lc{ident}-native-primary-example')
        if row is None or row['problem']!=ident or row['parameter']!=parameter or row['numbers']!=values:
            raise ValueError("native input differs from authorized frozen payload")
    for ident in IDS:
        for prefix,generated in (('small',small_inputs(ident)),('maximum',maximum_inputs(ident))):
            for label,values,parameter in generated:
                name=f'{prefix}-{ident}-{label}'
                if name in names:
                    raise ValueError("duplicate generated identity")
                validate_input(ident,values,parameter)
                names.add(name)
                answer.append({'name':name,'problem':ident,'domain':'original','parameter':parameter,'numbers':values,'analytic':None,'native_diagnostic':False})
    return answer


def tree_wire(nodes):
    if not nodes:
        return [0]
    queue,slots=[0],[]
    for index in queue:
        if index is None:
            slots.append([0])
        else:
            value,left,right=nodes[index]
            slots.append([1,value])
            queue.extend((left,right))
    while slots[-1]==[0]:
        slots.pop()
    return [len(slots),*[v for slot in slots for v in slot]]


def small_inputs(problem):
    if problem in (39,40):
        choices=(2,3,4) if problem==39 else (1,2,3)
        for size in range(1,5):
            for values in product(choices,repeat=size):
                if problem==39 and len(set(values))!=size:
                    continue
                for target in range(1,9):
                    yield f'{size}-{values}-{target}',[size,*values],target
    elif problem in (46,78,90,1046):
        choices=(1,2,3) if problem==1046 else (-1,0,1)
        for size in range(1,5):
            for values in product(choices,repeat=size):
                if problem in (46,78) and len(set(values))!=size:
                    continue
                yield f'{size}-{values}',[size,*values],0
    elif problem==51:
        for n in range(1,10):
            yield str(n),[],n
    elif problem in (98,100,102,104):
        shapes=[[],[[0,None,None]],[[0,1,None],[1,None,None]],[[0,None,1],[1,None,None]],[[0,1,2],[-1,None,None],[1,None,None]]]
        if problem==100:
            for i,first in enumerate(shapes):
                for j,second in enumerate(shapes):
                    yield f'{i}-{j}',[*tree_wire(first),*tree_wire(second)],0
        else:
            for i,nodes in enumerate(shapes):
                if problem==98 and not nodes:
                    continue
                yield str(i),tree_wire(nodes),0
            boundaries = {
                98: [
                    [[-2147483648, None, None]],
                    [[2147483647, None, None]],
                    [[0, 1, 2], [-2147483648, None, None], [2147483647, None, None]],
                    [[0, 1, 2], [2147483647, None, None], [-2147483648, None, None]],
                    [[-2147483648, 1, None], [-2147483648, None, None]],
                    [[2147483647, None, 1], [2147483647, None, None]],
                    [[0, 1, 2], [-2147483648, None, 3], [2147483647, None, None], [1, None, None]],
                ],
                104: [
                    [[-100, None, None]], [[100, None, None]],
                    [[-100, 1, 2], [100, None, None], [-100, None, None]],
                ],
            }
            for i, nodes in enumerate(boundaries.get(problem, [])):
                yield f'label-boundary-{i}', tree_wire(nodes), 0
    elif problem==146:
        operations=((0,0,0),(0,1,1),(1,0),(1,1))
        for capacity in (1,2):
            for size in range(5):
                for index,commands in enumerate(product(operations,repeat=size)):
                    yield f'{capacity}-{size}-{index}',[size,*[v for row in commands for v in row]],capacity
    elif problem==207:
        for count in range(1,4):
            pairs=list(product(range(count),repeat=2))
            for mask in range(1<<len(pairs)):
                edges=[pair for i,pair in enumerate(pairs) if mask&(1<<i)]
                yield f'{count}-{mask}',[len(edges),*[v for edge in edges for v in edge]],count
    elif problem==242:
        words=[v for n in range(1,4) for v in product((97,98),repeat=n)]
        for i,first in enumerate(words):
            for j,second in enumerate(words):
                yield f'{i}-{j}',[len(first),*first,len(second),*second],0
    elif problem==295:
        for size in range(1,5):
            for index,stream in enumerate(product((-1,0,1),repeat=size)):
                commands=[v for value in stream for v in (0,value,1)]
                yield f'{size}-{index}',[2*size,*commands],0
    elif problem==743:
        for count in (2,3):
            edges=[(u,v) for u in range(1,count+1) for v in range(1,count+1) if u!=v]
            for mask in range(1,1<<len(edges)):
                chosen=[(*pair,i%2) for i,pair in enumerate(edges) if mask&(1<<i)]
                for source in range(1,count+1):
                    yield f'{count}-{mask}-{source}',[count,len(chosen),*[v for row in chosen for v in row]],source
    elif problem==853:
        for size in range(1,4):
            for positions in combinations(range(4),size):
                for speeds in product((1,2,3),repeat=size):
                    yield f'{positions}-{speeds}',[size,*positions,*speeds],4


def maximum_inputs(problem):
    if problem==39:
        yield 'candidate-count',[30,*range(11,41)],40
        yield 'depth',[1,2],40
        yield 'unsorted-count',[30,*range(40,10,-1)],40
    elif problem==40:
        yield 'ones',[100,*([1]*100)],30
        yield 'mixed',[100,*([1,2,49,50]*25)],30
    elif problem in (46,78,90):
        size=6 if problem==46 else 10
        values=[-10,*range(-4,-4+size-2),10]
        yield 'distinct',[size,*values],0
        if problem==90:
            yield 'duplicates',[10,*([-10]*10)],0
    elif problem==51:
        yield 'all-nine-boards',[],9
    elif problem in (98,100,102,104):
        size={98:10000,100:100,102:2000,104:10000}[problem]
        for direction in ('left','right','alternating'):
            values=(list(range(size,0,-1)) if direction=='left' else list(range(size))) if problem==98 else [i%3-1 for i in range(size)]
            if problem==98 and direction=='alternating':
                values=[size-i//2 if i%2==0 else i//2 for i in range(size)]
            if problem == 98:
                if direction == 'left':
                    values[0], values[-1] = 2147483647, -2147483648
                elif direction == 'right':
                    values[0], values[-1] = -2147483648, 2147483647
                else:
                    values[0], values[1] = 2147483647, -2147483648
            elif problem == 104:
                values = [(-100, 100, 0)[i % 3] for i in range(size)]
            nodes=[[value,None,None] for value in values]
            for index in range(size-1):
                side=1 if direction=='left' or direction=='alternating' and index%2==0 else 2
                nodes[index][side]=index+1
            wire=tree_wire(nodes)
            yield direction,wire+wire if problem==100 else wire,0
            if problem==98:
                wrong=[row.copy() for row in nodes]
                wrong[-1][0]=wrong[0][0]
                yield direction+'-deep-duplicate',tree_wire(wrong),0
            if problem==100:
                wrong=[row.copy() for row in nodes]
                wrong[-1][0]=10000
                yield direction+'-last-label',[*wire,*tree_wire(wrong)],0
        nodes=[[0,2*i+1 if 2*i+1<size else None,2*i+2 if 2*i+2<size else None] for i in range(size)]
        if problem==98:
            order=inorder(nodes)
            assert len(order)==size
            stack,current,rank=[],0,0
            while stack or current is not None:
                if current is not None:
                    stack.append(current);current=nodes[current][1]
                else:
                    current=stack.pop();nodes[current][0]=rank;rank+=1;current=nodes[current][2]
            minimum = next(i for i, row in enumerate(nodes) if row[0] == 0)
            maximum = next(i for i, row in enumerate(nodes) if row[0] == size - 1)
            nodes[minimum][0], nodes[maximum][0] = -2147483648, 2147483647
        elif problem == 104:
            for i, row in enumerate(nodes):
                row[0] = (-100, 100, 0)[i % 3]
        wire=tree_wire(nodes)
        yield 'width',wire+wire if problem==100 else wire,0
    elif problem==146:
        for capacity in (1,3000):
            commands=[]
            for index in range(100000):
                key=index%10001
                commands.extend((0,key,index%100001,1,(key-1)%10001))
            yield f'capacity-{capacity}',[200000,*commands],capacity
        commands=[v for index in range(100000) for v in (0,index%3000,100000,1,index%3000)]
        yield 'overwrite-hit',[200000,*commands],3000
    elif problem==207:
        edges=[(i+1,i) for i in range(1999)]
        edges += [(i+2,i) for i in range(1998)]
        edges += [(i+3,i) for i in range(1003)]
        assert len(edges)==5000
        yield 'acyclic',[5000,*[v for edge in edges for v in edge]],2000
        yield 'cycle',[5000,*[v for edge in [*edges[:-1],(0,1999)] for v in edge]],2000
        yield 'isolated-self',[1,1999,1999],2000
    elif problem==242:
        first=[97+i%26 for i in range(50000)]
        yield 'anagram',[50000,*first,50000,*reversed(first)],0
        wrong=first.copy();wrong[-1]=122 if wrong[-1]!=122 else 97
        yield 'last-mismatch',[50000,*first,50000,*wrong],0
    elif problem==295:
        commands=[v for index in range(25000) for v in (0,-100000 if index%2==0 else 100000,1)]
        yield 'interleaved',[50000,*commands],0
        commands=[v for index in range(49999) for v in (0,index%200001-100000)]
        yield 'last-query',[50000,*commands,1],0
    elif problem==743:
        pairs=[(u,v) for u in range(1,101) for v in range(1,101) if u!=v]
        edges=[(*pair,0 if i%2 else 100) for i,pair in enumerate(pairs[:6000])]
        yield 'edge-count',[100,6000,*[v for edge in edges for v in edge]],1
        yield 'source-last',[100,6000,*[v for edge in edges for v in edge]],100
        edges=[(u,v,100) for u,v in pairs if u!=100 and v!=100][:6000]
        yield 'unreachable',[100,6000,*[v for edge in edges for v in edge]],1
    elif problem==853:
        positions=list(range(100000))
        yield 'equal-speed',[100000,*positions,*([1000000]*100000)],1000000
        yield 'all-merged',[100000,*positions,*[1000000-p for p in positions]],1000000
        yield 'permuted',[100000,*reversed(positions),*([1]*100000)],1000000
        yield 'close-ratios',[2,0,1,999999,999998],1000000
        yield 'close-ratios-separate',[2,0,1,1000000,999999],999999
    elif problem==1046:
        yield 'equal',[30,*([1000]*30)],0
        yield 'mixed',[30,*([1,1000]*15)],0
        yield 'nearby',[30,*range(971,1001)],0
